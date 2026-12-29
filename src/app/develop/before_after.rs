//! Lightroom's Before/After views in Develop: Before alone, full frame (\), or beside
//! the edit left/right (Y) or top/bottom (Alt+Y), or split across one photo (Shift+Y).
//!
//! Before belongs to the open photo and is not saved with the edit, as in Lightroom:
//! the photo's starting settings until a History step or snapshot is copied to it, or
//! the edit is. It never takes edits; panels and tools act on the edit (After), and
//! copying Before to After or swapping them is one History step. Both sides share zoom
//! and pan, and Before is framed with the edit's crop and orientation so the two line
//! up. Before renders in its own lane of the renderer, once per view: editing After
//! does not render it again.
//!
//! Each side is named by a caption over its photo's top-left corner, off the
//! picture ([`caption`]), not a badge on it.
//!
//! Reference View (see `reference`) is not one of these views but a panel docked
//! beside the photo's view, rendered in a lane of its own ([`Side::Reference`]).
//! The photo's view shows any of these views beside it, Before beside the edit
//! included, and each side keeps its own textures. The panel keeps tools open,
//! where Before beside the edit closes them (see [`Compare::before_beside`]).
use crate::app::Editor;
use crate::app::develop::state::{Picture, TextureMode};
use crate::app::ui::design::{space, text};
use crate::rendered::ClipOverlay;
use crate::{camera_data::CameraImage, develop::Geometry, model::recipe::Recipe};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::{path::PathBuf, sync::Arc};

/// What Develop shows of the photo being edited: the edit, Before alone, the
/// camera's JPEG, or Before beside the edit. Whether the reference's panel is open
/// beside it is [`Editor::reference_view`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Compare {
    /// The edit alone (Lightroom's Loupe).
    #[default]
    Off,
    /// Before alone, full frame.
    BeforeOnly,
    /// The camera's embedded JPEG in place of the photo (see `camera_thumbnail`).
    CameraThumbnail,
    /// Before and After side by side, each the whole photo.
    SideBySide(Axis),
    /// One photo, Before on one side of a line and After on the other.
    Split(Axis),
}
/// Which way the two sides are laid out: Before left or on top.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Axis {
    #[default]
    LeftRight,
    TopBottom,
}
impl Axis {
    /// The other way.
    pub(in crate::app) fn other(self) -> Self {
        match self {
            Self::LeftRight => Self::TopBottom,
            Self::TopBottom => Self::LeftRight,
        }
    }
}

/// A side-by-side layout fitted to the room and the two photos' shapes,
/// unless one was chosen by hand: the reference's panel beside the photo's
/// view. Before beside the edit isn't fitted: it goes the way its key says,
/// as in Lightroom (Y left and right, Alt+Y top and bottom).
///
/// It is fitted again only when what it was fitted for changes (see
/// [`FitKey`]): the viewport's size or a photo, never an edit, so a crop
/// dragged from landscape to portrait doesn't flip it under the pointer. A
/// layout chosen by hand lasts until [`FitKey::keeps`] changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct Fitted {
    key: Option<FitKey>,
    /// The layout that fits best.
    pub(in crate::app) best: Axis,
    /// The layout chosen by hand, the other one, if it was.
    pub(in crate::app) chosen: Option<Axis>,
}
/// What a [`Fitted`] layout was fitted for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct FitKey {
    /// The photo a layout chosen by hand lasts for: the reference.
    pub(in crate::app) keeps: Option<crate::catalog::PhotoId>,
    /// The other photo shown, if any.
    pub(in crate::app) beside: Option<crate::catalog::PhotoId>,
    /// The two photos' sizes in pixels, as decoded: zero until they are.
    pub(in crate::app) sizes: [[u32; 2]; 2],
    /// The viewport's size, in whole points.
    pub(in crate::app) viewport: [u32; 2],
}
impl Fitted {
    /// Whether the layout was fitted for `key`'s photo and viewport, whatever
    /// the photos' sizes then.
    pub(in crate::app) fn fitted_for_view(&self, key: &FitKey) -> bool {
        self.key
            .is_some_and(|k| k.keeps == key.keeps && k.viewport == key.viewport)
    }
    /// Whether the layout was fitted for this `viewport` size, for any photo.
    pub(in crate::app) fn fitted_for_viewport(&self, viewport: [u32; 2]) -> bool {
        self.key.is_some_and(|k| k.viewport == viewport)
    }
    /// The layout shown: the one chosen by hand, or the one that fits best.
    pub(in crate::app) fn axis(&self) -> Axis {
        self.chosen.unwrap_or(self.best)
    }
    /// Fits the layout again with `best` when `key` changed since; a layout
    /// chosen by hand goes when the photo it was chosen for does.
    pub(in crate::app) fn fit(&mut self, key: FitKey, best: impl FnOnce() -> Axis) -> Axis {
        if self.key != Some(key) {
            if self.key.is_some_and(|k| k.keeps != key.keeps) {
                self.chosen = None;
            }
            self.key = Some(key);
            self.best = best();
            // Chosen by hand is the other way than the best: a layout that
            // now fits best is no longer flipped.
            if self.chosen == Some(self.best) {
                self.chosen = None;
            }
        }
        self.axis()
    }
    /// The other layout than the one that fits best, chosen by hand, or with
    /// `flipped` false the one that fits best again.
    pub(in crate::app) fn choose(&mut self, flipped: bool) {
        self.chosen = flipped.then(|| self.best.other());
    }
}

/// Of the two ways to lay out `first` (taking `share` of `area`) and `second`,
/// sizes in pixels, the one that shows them larger: the one where the smaller
/// of the two, each fitted in its side, is the larger. Left and right when
/// they tie.
pub(in crate::app) fn best_axis(area: Vec2, first: Vec2, second: Vec2, share: f32) -> Axis {
    let fitted = |side: Vec2, photo: Vec2| {
        if photo.x <= 0. || photo.y <= 0. {
            return 0.;
        }
        let k = (side.x / photo.x).min(side.y / photo.y);
        k * k * photo.x * photo.y
    };
    let shown = |axis| {
        let (a, b) = match axis {
            Axis::LeftRight => (
                Vec2::new(area.x * share, area.y),
                Vec2::new(area.x * (1. - share), area.y),
            ),
            Axis::TopBottom => (
                Vec2::new(area.x, area.y * share),
                Vec2::new(area.x, area.y * (1. - share)),
            ),
        };
        fitted(a, first).min(fitted(b, second))
    };
    if shown(Axis::TopBottom) > shown(Axis::LeftRight) * 1.001 {
        Axis::TopBottom
    } else {
        Axis::LeftRight
    }
}

impl Compare {
    /// Before is on screen, alone or with the edit.
    pub(in crate::app) fn shows_before(self) -> bool {
        matches!(
            self,
            Self::BeforeOnly | Self::SideBySide(_) | Self::Split(_)
        )
    }
    /// Before alone: the panels are disabled, as nothing they change is shown.
    pub(in crate::app) fn before_only(self) -> bool {
        matches!(self, Self::BeforeOnly | Self::CameraThumbnail)
    }
    /// The photo is rendered with Before's settings, alone. Not the camera thumbnail,
    /// which shows no render: under it, and outside Develop, the photo is the edit.
    pub(in crate::app) fn renders_before_alone(self) -> bool {
        self == Self::BeforeOnly
    }
    /// Before beside the edit, where a tool's marks and clicks could be taken for
    /// Before's: tools close, as in Lightroom. Not Reference View, where the other
    /// photo is never edited and tools work on the edit beside it.
    pub(in crate::app) fn before_beside(self) -> bool {
        matches!(self, Self::SideBySide(_) | Self::Split(_))
    }
    /// `view`, or back to the edit alone when `view` is already shown: what its key
    /// does, as Y, Alt+Y, Shift+Y and \ do in Lightroom.
    pub(in crate::app) fn toggled(self, view: Self) -> Self {
        if self == view { Self::Off } else { view }
    }
}

/// Where a side's photo is laid out (`area`, which zoom and pan place it in) and the
/// part of the screen it shows in (`clip`): the same in side-by-side views, half of
/// the area in split ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Pane {
    pub(in crate::app) area: Rect,
    pub(in crate::app) clip: Rect,
}
/// The viewport's panes for a view: After always, Before when it shows beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Panes {
    pub(in crate::app) after: Pane,
    pub(in crate::app) before: Option<Pane>,
}
/// Space between the two sides of a side-by-side view.
const GAP: f32 = space::S;
/// The room over each side of a side-by-side or split view for its
/// [`caption`], so that the caption never covers the photo above it; under
/// the photo for the lower half of a split top and bottom.
pub(in crate::app) const CAPTION_ROW: f32 = 20.;

/// Lays out `area` for `compare`. Beside each other, the sides leave a
/// [`CAPTION_ROW`] over their photos; split top and bottom, under it too.
pub(in crate::app) fn panes(compare: Compare, area: Rect) -> Panes {
    // The first side takes half of `area`, less half of `gap`.
    let halves = |area: Rect, axis: Axis, gap: f32| {
        let x = area.center().x;
        let y = area.center().y;
        match axis {
            Axis::LeftRight => (
                Rect::from_min_max(area.min, Pos2::new(x - gap / 2., area.bottom())),
                Rect::from_min_max(Pos2::new(x + gap / 2., area.top()), area.max),
            ),
            Axis::TopBottom => (
                Rect::from_min_max(area.min, Pos2::new(area.right(), y - gap / 2.)),
                Rect::from_min_max(Pos2::new(area.left(), y + gap / 2.), area.max),
            ),
        }
    };
    let captioned = |r: Rect| Rect::from_min_max(r.min + Vec2::new(0., CAPTION_ROW), r.max);
    let whole = Pane { area, clip: area };
    match compare {
        Compare::Off | Compare::BeforeOnly | Compare::CameraThumbnail => Panes {
            after: whole,
            before: None,
        },
        Compare::SideBySide(axis) => {
            let (before, after) = halves(area, axis, GAP);
            let pane = |r| {
                let r = captioned(r);
                Pane { area: r, clip: r }
            };
            Panes {
                after: pane(after),
                before: Some(pane(before)),
            }
        }
        Compare::Split(axis) => {
            let mut area = captioned(area);
            if axis == Axis::TopBottom {
                area.max.y -= CAPTION_ROW;
            }
            let (before, after) = halves(area, axis, 0.);
            Panes {
                after: Pane { area, clip: after },
                before: Some(Pane { area, clip: before }),
            }
        }
    }
}

/// Where Before's photo sits, given where After's does: moved with its pane, so the
/// same part of the photo is under the same place in each. A Before of another size
/// (its own Transform) is placed in its pane on its own.
pub(in crate::app) fn before_rect(after: Rect, panes: &Panes, same_size: bool) -> Option<Rect> {
    let before = panes.before?;
    same_size.then(|| after.translate(before.area.min - panes.after.area.min))
}
/// The point on After's photo that `pos` on Before's shows, so a click on either side
/// zooms to the same place.
pub(in crate::app) fn to_after(pos: Pos2, before: Rect, after: Rect) -> Pos2 {
    after.min + (pos - before.min) / before.size() * after.size()
}

/// A photo rendered beside the edit, in its own lane with its own textures, so
/// each can show while the other does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Side {
    /// Before, beside the edit in the photo's view.
    Before,
    /// The reference photo, in its panel.
    Reference,
}
impl Side {
    /// Its name, as the photos' captions and the HDR notes give it.
    pub(in crate::app) fn name(self) -> &'static str {
        match self {
            Side::Before => "Before",
            Side::Reference => "Reference",
        }
    }
    fn pane(self) -> crate::app::worker::Pane {
        match self {
            Side::Before => crate::app::worker::Pane::Before,
            Side::Reference => crate::app::worker::Pane::Reference,
        }
    }
}

/// What a side was last rendered with: the same job is not rendered again.
#[derive(Clone)]
struct SideJob {
    image: Arc<CameraImage>,
    recipe: Recipe,
    /// The AI Denoise source the render captured: a newer result renders again.
    ai: Option<crate::develop::AiSource>,
    region: Option<[u32; 4]>,
    max_edge: u32,
    monitor: Option<PathBuf>,
    clipping: ClipOverlay,
    /// The display headroom its HDR master's GPU preview is asked for at, if due.
    hdr: Option<f32>,
    /// Extension filter host generation when this side job was submitted.
    filters_gen: u64,
    /// How HDR edits render SDR previews.
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
}
/// The photo a side beside the edit renders, its settings, the 100% region and
/// the long edge of its whole photo.
pub(in crate::app) struct SecondSide<'a> {
    pub(in crate::app) image: &'a Arc<CameraImage>,
    pub(in crate::app) recipe: &'a Recipe,
    pub(in crate::app) region: Option<[u32; 4]>,
    pub(in crate::app) max_edge: u32,
}
impl PartialEq for SideJob {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.image, &other.image)
            && self.recipe == other.recipe
            && self.ai == other.ai
            && self.region == other.region
            && self.max_edge == other.max_edge
            && self.monitor == other.monitor
            && self.clipping == other.clipping
            && self.hdr == other.hdr
            && self.filters_gen == other.filters_gen
            && self.sdr_rendition == other.sdr_rendition
    }
}

/// The render of a [`Side`] beside the edit: its own task and textures, like the
/// edit's.
#[derive(Default)]
pub(in crate::app) struct SidePreview {
    pub(in crate::app) task: crate::app::task::Task,
    /// The last whole-photo render, and a 100% region drawn over it.
    pub(in crate::app) texture: Option<Picture>,
    pub(in crate::app) region: Option<Picture>,
    pub(in crate::app) mode: TextureMode,
    pending_mode: TextureMode,
    /// The size of the (cropped) photo whose pixels the region in `mode`, and in
    /// `pending_mode`, counts, as [`super::state::PreviewState::region_frame`].
    frame: [u32; 2],
    pending_frame: [u32; 2],
    /// The job asked for last, rendered or on its way.
    submitted: Option<SideJob>,
}
impl SidePreview {
    /// Whether it holds a render, or waits for one: asked for, or still
    /// running after its job was forgotten.
    pub(in crate::app) fn holds_anything(&self) -> bool {
        self.submitted.is_some()
            || self.task.is_running()
            || self.texture.is_some()
            || self.region.is_some()
    }
    /// Drops what the side showed, e.g. when it leaves the screen or the photo
    /// changes.
    pub(in crate::app) fn clear(&mut self) {
        self.task.invalidate();
        self.texture = None;
        self.region = None;
        self.mode = TextureMode::Whole;
        self.submitted = None;
    }
    /// The render asked for last is a 100% region.
    #[cfg(test)]
    pub(in crate::app) fn zoomed(&self) -> bool {
        matches!(self.pending_mode, TextureMode::Region(_))
    }
    /// Asks for its job again on the next schedule, e.g. after its textures were lost.
    #[cfg(test)]
    pub(in crate::app) fn forget_job(&mut self) {
        self.submitted = None;
    }
}

pub(in crate::app) use crate::edit_session::before_after::Transfer;

impl Editor {
    /// The settings Before shows: those copied to it, else the photo's starting
    /// settings (its raw defaults), framed as the edit on screen is (a hovered
    /// preset's crop included), and with After's rendered lens profile when
    /// [`super::state::ViewState::before_match_lens_profile`] is on.
    pub(in crate::app) fn before_settings(&self) -> Recipe {
        let on_screen = self.settings_on_screen();
        let framed =
            crate::edit_session::before_after::framed_like(self.before_unframed(), on_screen);
        if self.view.before_match_lens_profile {
            let default_lens_builtin = self
                .core
                .document
                .full()
                .is_none_or(|i| i.metadata.lens.as_ref().is_none_or(|l| l.default_on));
            crate::edit_session::before_after::match_lens_profile(
                framed,
                on_screen,
                default_lens_builtin,
            )
        } else {
            framed
        }
    }
    /// Toggles whether Before/After views apply After's rendered lens profile
    /// corrections to Before for display, persists the choice and re-renders
    /// Before when it is on screen.
    pub(in crate::app) fn toggle_before_match_lens_profile(&mut self) {
        self.view.before_match_lens_profile = !self.view.before_match_lens_profile;
        if let Err(e) = self.save_session() {
            self.core
                .messages
                .fail(format!("Match lens profile not saved: {e:#}"));
        }
        if self.view.compare.shows_before() {
            self.schedule();
        }
    }
    /// Before's settings as copied to it, else the photo's starting settings.
    fn before_unframed(&self) -> Recipe {
        self.core
            .document
            .before
            .clone()
            .unwrap_or_else(|| self.photo_defaults().map(|d| d.recipe).unwrap_or_default())
    }
    /// Shows `view` in the photo's view. Before beside the edit closes any tool
    /// (see [`Compare::before_beside`]). The reference's panel, beside the
    /// photo's view, stays as it is.
    pub(in crate::app) fn set_compare(&mut self, view: Compare) {
        if view.before_beside() {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        self.view.compare = view;
        if view.shows_before() {
            self.view.before_view = view;
        }
        if view == Compare::CameraThumbnail {
            self.start_camera_thumbnail();
        }
    }
    /// Y (left and right) or Alt+Y (top and bottom), as in Lightroom: Before
    /// side by side with the edit that way, whatever the window's shape, or
    /// the edit alone again when it shows so already.
    pub(in crate::app) fn toggle_side_by_side(&mut self, axis: Axis) {
        self.set_compare(self.view.compare.toggled(Compare::SideBySide(axis)));
    }
    /// The edit's size as framed, and as decoded: a landscape photo's, and
    /// zero pixels, until it is.
    pub(in crate::app) fn edit_size(&self) -> (Vec2, [u32; 2]) {
        self.core
            .document
            .full()
            .map(|image| {
                let g = Geometry::new(image, &self.effective_recipe(), 0);
                (
                    Vec2::new(g.width as f32, g.height as f32),
                    [image.width, image.height],
                )
            })
            .unwrap_or((Vec2::new(3., 2.), [0, 0]))
    }
    /// A tool opened while Before is beside the edit goes back to the edit alone.
    pub(in crate::app) fn leave_compare_for_tools(&mut self) {
        if self.view.compare.before_beside()
            && self.view.tool() != crate::app::develop::state::Tool::None
        {
            self.view.compare = Compare::Off;
        }
    }
    /// Copy or swap settings between Before and After.
    pub(in crate::app) fn transfer(&mut self, transfer: Transfer) {
        // Framed as the edit itself, never by a preset only hovered.
        let out = crate::edit_session::before_after::transfer(
            transfer,
            self.before_unframed(),
            self.core.document.edit.recipe(),
        );
        if let Some(before) = out.before {
            self.core.document.before = Some(before);
        }
        if let Some((edit, step)) = out.after {
            self.replace_edit(edit, Some(step));
        }
        self.schedule();
    }
    /// History's Copy History Step Settings to Before: History state `at`.
    pub(in crate::app) fn before_from_history(&mut self, at: crate::edit_session::history::Mark) {
        if let Some(state) = self
            .core
            .document
            .edit
            .history()
            .state(at, self.core.document.edit.recipe())
        {
            self.set_before(state);
        }
    }
    /// Before shows `settings` from now on, for this photo.
    pub(in crate::app) fn set_before(&mut self, settings: Recipe) {
        self.core.document.before = Some(settings);
        self.schedule();
    }
    /// Before as rendered: switched-off panels left out, as the edit's.
    pub(in crate::app) fn before_settings_rendered(&self) -> Recipe {
        let r = self.before_settings();
        if r.panels.all_on() {
            r
        } else {
            r.as_rendered().into_owned()
        }
    }
    /// Something shows beside the photo, rendered separately: Before beside the
    /// edit, or the reference's panel.
    pub(in crate::app) fn two_up(&self) -> bool {
        self.side_shown(Side::Before) || self.side_shown(Side::Reference)
    }
    /// Whether `side` is on screen: Before beside the edit, or the reference's
    /// panel.
    pub(in crate::app) fn side_shown(&self, side: Side) -> bool {
        match side {
            Side::Before => self.view.compare.before_beside(),
            Side::Reference => self.reference_view(),
        }
    }
    /// What `side` renders, with the zoom it is shown at, while it shows.
    fn side_source(
        &self,
        side: Side,
    ) -> Option<(Arc<CameraImage>, Recipe, crate::app::view::navigator::Zoom)> {
        if !self.side_shown(side) {
            return None;
        }
        let (image, recipe, zoom) = match side {
            Side::Reference => {
                let shown = self.reference_side()?;
                (shown.image, shown.recipe, self.reference.zoom)
            }
            Side::Before => {
                let image = self.core.document.full()?.clone();
                let before_recipe = self.before_settings();
                let before_rendered = if before_recipe.panels.all_on() {
                    before_recipe.clone()
                } else {
                    before_recipe.as_rendered().into_owned()
                };
                let mut zoom = self.render_zoom();
                let after_rendered = self.effective_recipe();
                if let (Some(before_eff), Some(after_eff)) = (
                    self.effective_image_for(&before_rendered),
                    self.effective_image_for(&after_rendered),
                ) {
                    zoom.level *= after_eff.width as f32 / before_eff.width.max(1) as f32;
                }
                (image, before_recipe, zoom)
            }
        };
        // Switched-off panels left out, as the edit's.
        let recipe = if recipe.panels.all_on() {
            recipe
        } else {
            recipe.as_rendered().into_owned()
        };
        Some((image, recipe, zoom))
    }
    /// Renders each side beside the edit, Before and the reference, when its
    /// view changed; edits to After alone do not render Before again. A side
    /// that leaves the screen frees its textures.
    pub(in crate::app) fn schedule_sides(&mut self) {
        for side in [Side::Before, Side::Reference] {
            self.schedule_side(side);
        }
    }
    fn schedule_side(&mut self, side: Side) {
        let Some((image, recipe, zoom)) = self.side_source(side) else {
            let shown = self.preview.side_mut(side);
            if shown.holds_anything() {
                shown.clear();
            }
            return;
        };
        let geom_image = match side {
            Side::Before => self
                .effective_image_for(&recipe)
                .unwrap_or_else(|| image.clone()),
            Side::Reference => self.reference_effective_image(&image, &recipe),
        };
        let geometry = Geometry::new(&geom_image, &recipe, 0);
        // Rendered for the room it is shown in: the reference's panel, or Before's
        // side, the same size as the edit's.
        let viewport = match side {
            Side::Reference if self.reference.viewport.min_elem() > 0. => self.reference.viewport,
            _ => self.view.viewport,
        };
        let region = zoom.render_region(
            [viewport.x, viewport.y],
            geometry.width,
            geometry.height,
            self.preview
                .side(side)
                .submitted
                .as_ref()
                .and_then(|j| j.region),
        );
        let max_edge =
            crate::app::develop::workflow::render_edges(&zoom, viewport, &geometry).max_edge;
        let hdr = self
            .hdr_side_refused()
            .and_then(|()| self.hdr_due_for(&image, &recipe, region, max_edge))
            .ok()
            .map(|due| due.key.headroom());
        let filters_gen = self.core.extensions.filters.generation();
        let sdr_rendition = self.core.session.sdr_rendition;
        let job = SideJob {
            region,
            max_edge,
            ai: self.core.document.ai_source_for(&image, &recipe),
            image,
            recipe,
            monitor: self.view.display_profile(),
            clipping: self.view.clipping.overlay(),
            hdr,
            filters_gen,
            sdr_rendition,
        };
        if self.preview.side(side).submitted.as_ref() == Some(&job) {
            return;
        }
        let filters = self.core.extensions.filters.resolve(&job.recipe);
        self.preview.note_start();
        let shown = self.preview.side_mut(side);
        let (id, cancel) = shown.task.start();
        shown.pending_mode = job.region.map_or(TextureMode::Whole, TextureMode::Region);
        shown.pending_frame = [geometry.width, geometry.height];
        shown.submitted = Some(job.clone());
        self.core.renderer.submit(crate::app::worker::RenderJob {
            id,
            pane: side.pane(),
            image: job.image,
            max_edge: job.max_edge,
            cancel,
            recipe: job.recipe,
            region: job.region,
            monitor: job.monitor,
            clipping: job.clipping,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: crate::app::worker::Overlay::None,
            ai: job.ai,
            // A side's master shows no marks: J beside the edit is its SDR rendition's.
            hdr: job.hdr.map(|headroom| crate::app::worker::HdrJob {
                headroom,
                marks: None,
            }),
            measure_crop: None,
            drafts: self.core.session.draft_previews,
            filters,
            sdr_rendition: job.sdr_rendition,
        });
    }
    /// A render of `side` arrived.
    pub(in crate::app) fn side_rendered(
        &mut self,
        side: Side,
        ctx: &egui::Context,
        preview: crate::app::worker::PreviewSurface,
        stage: crate::app::worker::RenderStage,
        task: u64,
    ) {
        let region = matches!(self.preview.side(side).pending_mode, TextureMode::Region(_));
        let name = match side {
            Side::Before => "before",
            Side::Reference => "reference",
        };
        match preview {
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image, display_rgb, ..
            } => {
                let size = [image.width as usize, image.height as usize];
                let image = egui::ColorImage::from_rgb(size, &display_rgb);
                let before = self.preview.side_mut(side);
                let slot = if region {
                    &mut before.region
                } else {
                    &mut before.texture
                };
                Picture::upload(slot, ctx, name, image);
            }
            crate::app::worker::PreviewSurface::GpuLease { sdr, hdr, .. } => {
                if let Some(sdr) = self.presentation.present_lease(sdr) {
                    let hdr = hdr.and_then(|h| {
                        let lease = self.presentation.present_lease(h.texture)?;
                        Some(crate::app::develop::state::PresentedHdr::from_lease(
                            lease,
                            h.job.headroom,
                            h.job.marks,
                        ))
                    });
                    let before = self.preview.side_mut(side);
                    let slot = if region {
                        &mut before.region
                    } else {
                        &mut before.texture
                    };
                    *slot = Some(Picture::presented_lease(sdr, hdr));
                }
            }
            crate::app::worker::PreviewSurface::ReadbackRgba8 {
                width,
                height,
                rgba,
            } => {
                let size = [width as usize, height as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                let before = self.preview.side_mut(side);
                let slot = if region {
                    &mut before.region
                } else {
                    &mut before.texture
                };
                Picture::upload(slot, ctx, name, image);
            }
        }
        let before = self.preview.side_mut(side);
        before.mode = before.pending_mode;
        before.frame = before.pending_frame;
        if stage != crate::app::worker::RenderStage::Draft {
            before.task.finish(task);
        }
    }
    /// Draws Before in its pane beside the edit, whose photo sits at `after` in
    /// `panes.after`, and captions both sides. Returns where Before's photo is
    /// drawn.
    pub(in crate::app) fn before_pane_ui(
        &mut self,
        ui: &egui::Ui,
        panes: &Panes,
        after: Rect,
    ) -> Option<Rect> {
        let pane = panes.before?;
        let before_rendered = self.before_settings_rendered();
        let after_rendered = self.effective_recipe();
        let same_size = self.core.document.full().is_none_or(|im| {
            let b = Geometry::new(im, &before_rendered, 0);
            let a = Geometry::new(im, &after_rendered, 0);
            (b.width, b.height) == (a.width, a.height)
        });
        let before_eff = self.effective_image_for(&before_rendered);
        let after_eff = self.effective_image_for(&after_rendered);
        let before_eff_geometry = before_eff
            .as_ref()
            .map(|im| Geometry::new(im, &before_rendered, 0));
        let rect = before_rect(after, panes, same_size).unwrap_or_else(|| {
            let size = before_eff_geometry
                .as_ref()
                .map_or([after.width(), after.height()], |b| {
                    [b.width as f32, b.height as f32]
                });
            let mut zoom = self.render_zoom();
            if let (Some(b_img), Some(a_img)) = (&before_eff, &after_eff) {
                zoom.level *= a_img.width as f32 / b_img.width.max(1) as f32;
            }
            let ppp = ui.ctx().pixels_per_point();
            crate::app::view::navigator::rect_from_plain(zoom.photo_rect(
                crate::app::view::navigator::rect_to_plain(pane.area),
                size,
                ppp,
            ))
        });
        if let Some(g) = &before_eff_geometry {
            self.paint_side(Side::Before, ui, pane, rect, g);
        }
        if matches!(self.view.compare, Compare::Split(_)) {
            let line = match self.view.compare {
                Compare::Split(Axis::TopBottom) => {
                    [pane.clip.left_bottom(), pane.clip.right_bottom()]
                }
                _ => [pane.clip.right_top(), pane.clip.right_bottom()],
            };
            // Across the photo only: a photo narrower or shorter than the view
            // leaves room above and below, or beside it, for no line.
            ui.painter()
                .with_clip_rect(pane.area.intersect(after))
                .line_segment(line, egui::Stroke::new(1., Color32::from_white_alpha(200)));
        }
        let backdrop = self.view.backdrop;
        caption(ui, backdrop, rect, pane, "Before");
        caption(ui, backdrop, after, panes.after, "After");
        Some(rect)
    }
    /// A render of `side` failed. The side keeps its failed job, so it is not
    /// retried until its view changes.
    pub(in crate::app) fn side_failed(&mut self, side: Side, id: u64, error: &str) {
        self.core.messages.warn(format!("{}: {error}", side.name()));
        self.preview.side_mut(side).task.finish(id);
    }
    /// Draws `side`, Before or the reference photo, at `rect` in `pane`: the
    /// whole photo and a 100% region over it, or a spinner while it has neither.
    /// Each is its SDR rendition, with its HDR master over it when that is due.
    pub(in crate::app) fn paint_side(
        &mut self,
        side: Side,
        ui: &egui::Ui,
        pane: Pane,
        rect: Rect,
        g: &Geometry,
    ) {
        let painter = ui.painter().with_clip_rect(pane.clip);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        let due = self.hdr_side_due(side);
        let hdr = |p: &Picture| {
            crate::app::develop::viewport::gpu_hdr_for(Some(p), due.as_ref().ok()).map(|h| h.id)
        };
        let job = |p: &Picture| {
            crate::app::develop::viewport::gpu_hdr_for(Some(p), due.as_ref().ok()).map(|h| h.job())
        };
        let mut gpu = crate::app::develop::viewport::GpuHdr::default();
        let before = self.preview.side(side);
        match &before.texture {
            Some(texture) => {
                let hdr = hdr(texture);
                gpu.whole = job(texture);
                for id in std::iter::once(texture.id()).chain(hdr) {
                    painter.image(id, rect, uv, Color32::WHITE);
                }
            }
            // Waiting for its first render; a 100% region alone is drawn below.
            None if before.region.is_none() => {
                let at = Rect::from_center_size(pane.clip.center(), Vec2::splat(18.));
                crate::app::ui::widgets::paint_spinner(ui, at, None);
            }
            None => {}
        }
        if let (TextureMode::Region(region), Some(texture)) = (before.mode, &before.region) {
            let hdr = hdr(texture);
            gpu.region = job(texture);
            for id in std::iter::once(texture.id()).chain(hdr) {
                painter.image(
                    id,
                    region_on(rect, before.frame, region),
                    uv,
                    Color32::WHITE,
                );
            }
        }
        self.hdr_preview_ui(&painter, rect, g, due, Some(side), gpu);
    }
    /// What `side` last asked its SDR rendition for.
    pub(in crate::app) fn side_submitted(&self, side: Side) -> Option<SecondSide<'_>> {
        let job = self.preview.side(side).submitted.as_ref()?;
        Some(SecondSide {
            image: &job.image,
            recipe: &job.recipe,
            region: job.region,
            max_edge: job.max_edge,
        })
    }
    /// An edit is about to render: a render of a side still running would hold it
    /// up on the renderer's one thread, so it is cancelled and asked for again
    /// behind it.
    pub(in crate::app) fn yield_sides(&mut self) {
        for side in [Side::Before, Side::Reference] {
            let shown = self.preview.side_mut(side);
            if shown.task.is_running() {
                shown.task.invalidate();
                shown.submitted = None;
            }
        }
    }
}

/// Where the 100% region `[x, y, w, h]`, in pixels of a (cropped) photo `frame`
/// pixels in size, sits on screen, with the whole photo at `rect`.
pub(in crate::app) fn region_on(rect: Rect, frame: [u32; 2], [x, y, w, h]: [u32; 4]) -> Rect {
    let [width, height] = frame.map(|side| side.max(1) as f32);
    let at = |px: u32, py: u32| {
        Pos2::new(
            rect.left() + px as f32 / width * rect.width(),
            rect.top() + py as f32 / height * rect.height(),
        )
    };
    Rect::from_min_max(at(x, y), at(x + w, y + h))
}

/// "Before" or "After" over the top-left corner of the side `pane`, whose
/// photo is drawn at `photo`, as Lightroom names them. It sits just above the
/// photo, or above the pane where the photo runs past it, so it never covers
/// the picture: in the room [`panes`] leaves over each side, or for Before
/// alone in the margin around the photo's view. In a split view, After's
/// caption starts at the line; split top and bottom, After's lower half is
/// named under its bottom-left corner instead, in the room left there. Its
/// color reads on the `backdrop`.
pub(in crate::app) fn caption(
    ui: &egui::Ui,
    backdrop: crate::app::view::backdrop::Backdrop,
    photo: Rect,
    pane: Pane,
    text: &str,
) {
    let palette = crate::app::ui::theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(text::LABEL),
        crate::app::view::backdrop::text(backdrop, &palette, crate::app::ui::design::Tone::LABEL),
    );
    let shown = photo.intersect(pane.clip);
    let left = shown.left().max(pane.clip.left());
    // Up to the photo's view's margin, and no further.
    let room = crate::app::shell::workspace::PHOTO_MARGIN;
    let (top, clip) = if pane.clip.top() > pane.area.top() {
        // The lower half of a split, whose top is the line: under it.
        let edge = photo.bottom().min(pane.area.bottom());
        let top = (edge + space::XS).min(pane.area.bottom() + room - galley.size().y);
        let clip = Rect::from_min_max(
            Pos2::new(pane.clip.left(), edge),
            Pos2::new(pane.clip.right(), pane.area.bottom() + room),
        );
        (top, clip)
    } else {
        let edge = photo.top().max(pane.area.top());
        let top = (edge - space::XS - galley.size().y).max(pane.area.top() - room);
        let clip = Rect::from_min_max(
            Pos2::new(pane.clip.left(), pane.area.top() - room),
            Pos2::new(pane.clip.right(), edge),
        );
        (top, clip)
    };
    let at = Pos2::new(left, top);
    ui.painter()
        .with_clip_rect(clip)
        .galley(at, galley, Color32::PLACEHOLDER);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::navigator::Zoom;

    fn area() -> Rect {
        Rect::from_min_size(Pos2::new(10., 20.), Vec2::new(1000., 600.))
    }

    #[test]
    fn keys_toggle_their_view_and_move_between_views() {
        let lr = Compare::SideBySide(Axis::LeftRight);
        let tb = Compare::SideBySide(Axis::TopBottom);
        let split = Compare::Split(Axis::LeftRight);
        // Y twice: Left / Right, then the edit alone again.
        assert_eq!(Compare::Off.toggled(lr), lr);
        assert_eq!(lr.toggled(lr), Compare::Off);
        // Alt+Y and Shift+Y switch straight from one view to another.
        assert_eq!(lr.toggled(tb), tb);
        assert_eq!(tb.toggled(split), split);
        assert_eq!(split.toggled(Compare::BeforeOnly), Compare::BeforeOnly);
        assert!(lr.before_beside() && split.before_beside());
        assert!(!Compare::BeforeOnly.before_beside() && Compare::BeforeOnly.shows_before());
        assert!(!Compare::Off.shows_before());
    }

    /// Side by side or stacked, whichever shows the two photos larger.
    #[test]
    fn the_layout_that_shows_the_photos_larger_fits() {
        let widescreen = Vec2::new(1600., 900.);
        let (landscape, portrait) = (Vec2::new(3., 2.), Vec2::new(2., 3.));
        assert_eq!(
            best_axis(widescreen, portrait, portrait, 0.5),
            Axis::LeftRight
        );
        assert_eq!(
            best_axis(widescreen, landscape, landscape, 0.5),
            Axis::LeftRight
        );
        let tall = Vec2::new(900., 1200.);
        assert_eq!(best_axis(tall, landscape, landscape, 0.5), Axis::TopBottom);
        // Square photos in a square area: the same either way, left and right.
        let square = Vec2::splat(1.);
        assert_eq!(
            best_axis(Vec2::splat(800.), square, square, 0.5),
            Axis::LeftRight
        );
    }

    /// A fitted layout is fitted again only when what it fits changes, and a
    /// layout chosen by hand lasts until the photo it was chosen for changes.
    #[test]
    fn a_fitted_layout_is_kept_until_what_it_fits_changes() {
        use crate::catalog::PhotoId;
        let key = |keeps, viewport| FitKey {
            keeps: Some(PhotoId(keeps)),
            beside: None,
            sizes: [[600, 400], [0, 0]],
            viewport,
        };
        let mut f = Fitted::default();
        assert_eq!(
            f.fit(key(1, [900, 500]), || Axis::TopBottom),
            Axis::TopBottom
        );
        // The same key: not fitted again, whatever would fit now.
        assert_eq!(
            f.fit(key(1, [900, 500]), || Axis::LeftRight),
            Axis::TopBottom
        );
        f.choose(true);
        assert_eq!(f.axis(), Axis::LeftRight);
        // Resized: fitted again, the choice kept.
        assert_eq!(
            f.fit(key(1, [950, 500]), || Axis::TopBottom),
            Axis::LeftRight
        );
        // Another photo: the choice goes.
        assert_eq!(
            f.fit(key(2, [950, 500]), || Axis::TopBottom),
            Axis::TopBottom
        );
        assert_eq!(f.chosen, None);
    }

    #[test]
    fn side_by_side_panes_share_the_area_and_splits_share_the_photo() {
        let a = area();
        let p = panes(Compare::SideBySide(Axis::LeftRight), a);
        let before = p.before.unwrap();
        assert_eq!(before.area.size(), p.after.area.size());
        assert!(before.area.right() < p.after.area.left());
        assert_eq!(before.area.left(), a.left());
        assert_eq!(p.after.area.right(), a.right());
        let p = panes(Compare::SideBySide(Axis::TopBottom), a);
        assert!(p.before.unwrap().area.bottom() < p.after.area.top());
        // Split: one photo laid out over the whole area below the captions,
        // each side showing half.
        let p = panes(Compare::Split(Axis::LeftRight), a);
        let before = p.before.unwrap();
        let below = Rect::from_min_max(a.min + Vec2::new(0., CAPTION_ROW), a.max);
        assert_eq!((before.area, p.after.area), (below, below));
        assert_eq!(before.clip.right(), p.after.clip.left());
        assert_eq!(before.clip.width() + p.after.clip.width(), a.width());
        assert_eq!(panes(Compare::BeforeOnly, a).before, None);
        // Beside each other, a caption's room over each side.
        let p = panes(Compare::SideBySide(Axis::LeftRight), a);
        assert_eq!(p.after.area.top(), a.top() + CAPTION_ROW);
        assert_eq!(panes(Compare::Off, a).after.area, a);
    }

    #[test]
    fn zoom_and_pan_show_the_same_part_of_the_photo_on_both_sides() {
        let photo = Vec2::new(6000., 4000.);
        let zoomed = |level, pan| {
            let mut z = Zoom::default();
            z.set(level);
            z.pan = pan;
            z
        };
        for zoom in [
            Zoom::default(),
            zoomed(1., [0.3, 0.7]),
            zoomed(0.25, [0.9, 0.1]),
        ] {
            for view in [
                Compare::SideBySide(Axis::LeftRight),
                Compare::SideBySide(Axis::TopBottom),
                Compare::Split(Axis::TopBottom),
            ] {
                let p = panes(view, area());
                let after = crate::app::view::navigator::rect_from_plain(zoom.photo_rect(
                    crate::app::view::navigator::rect_to_plain(p.after.area),
                    [photo.x, photo.y],
                    2.,
                ));
                let before = before_rect(after, &p, true).unwrap();
                // Before, laid out in its own pane, lands where it is drawn.
                assert_eq!(
                    before,
                    crate::app::view::navigator::rect_from_plain(zoom.photo_rect(
                        crate::app::view::navigator::rect_to_plain(p.before.unwrap().area),
                        [photo.x, photo.y],
                        2.,
                    ))
                );
                // The middle of each pane shows the same point of the photo.
                let point = |rect: Rect, pane: Rect| (pane.center() - rect.min) / rect.size();
                let a = point(after, p.after.area);
                let b = point(before, p.before.unwrap().area);
                assert!((a - b).length() < 1e-5, "{view:?} {zoom:?}");
                // A click on Before zooms where the same point is on After.
                let click = before.min + before.size() * Vec2::new(0.25, 0.6);
                let on_after = to_after(click, before, after);
                assert!(
                    ((on_after - after.min) / after.size() - Vec2::new(0.25, 0.6)).length() < 1e-5
                );
            }
        }
    }

    fn editor() -> Editor {
        let ctx = egui::Context::default();
        Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        )
    }
    fn photo() -> Arc<CameraImage> {
        let (w, h) = (60, 40);
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: (0..w * h)
                .map(|i| [0.1 + (i % w) as f32 / 200.; 3])
                .collect(),
            metadata: crate::camera_data::Metadata {
                width: w,
                height: h,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }

    #[test]
    fn copying_before_to_after_and_swapping_are_history_steps() {
        let mut e = editor();
        let start = e.core.document.edit.recipe().clone();
        e.core.document.edit.setup_mut().exposure = 1.;
        e.core.document.edit.setup_mut().crop = [0.1, 0.1, 0.9, 0.9];
        e.commit_edit(start, None);
        let edited = e.core.document.edit.recipe().clone();
        // After's settings to Before: the edit and its History are left as they are.
        e.core.document.before = Some(Recipe {
            contrast: 0.3,
            ..Default::default()
        });
        e.transfer(Transfer::AfterToBefore);
        assert_eq!(e.core.document.before.as_ref(), Some(&edited));
        assert_eq!(*e.core.document.edit.recipe(), edited);
        assert_eq!(e.core.document.edit.history().steps().0.len(), 1);
        // Before's settings to After: one step, keeping the edit's crop, undone by Undo.
        e.core.document.before = Some(Recipe {
            contrast: 0.3,
            ..Default::default()
        });
        e.transfer(Transfer::BeforeToAfter);
        assert_eq!(e.core.document.edit.recipe().contrast, 0.3);
        assert_eq!(e.core.document.edit.recipe().exposure, 0.);
        assert_eq!(e.core.document.edit.recipe().crop, edited.crop);
        let (steps, _) = e.core.document.edit.history().steps();
        assert_eq!(steps.last().unwrap().name, "Copy Before Settings to After");
        e.undo();
        assert_eq!(*e.core.document.edit.recipe(), edited);
        // Swap: each side takes the other's settings, the edit's change as one step.
        e.transfer(Transfer::Swap);
        assert_eq!(e.core.document.edit.recipe().contrast, 0.3);
        assert_eq!(e.core.document.before.as_ref(), Some(&edited));
        let (steps, _) = e.core.document.edit.history().steps();
        assert_eq!(steps.last().unwrap().name, "Swap Before and After Settings");
        assert_eq!(e.before_settings().exposure, 1.);
        // Copying settings that are already the edit's records nothing.
        e.transfer(Transfer::AfterToBefore);
        e.transfer(Transfer::BeforeToAfter);
        // A preset only hovered lends Before its framing on screen, not to the edit.
        e.core.presets.preview = Some(Recipe {
            crop: [0.3, 0.3, 0.7, 0.7],
            ..Default::default()
        });
        e.transfer(Transfer::Swap);
        assert_eq!(e.core.document.edit.recipe().crop, edited.crop);
        e.core.presets.preview = None;
        e.transfer(Transfer::Swap);
        // Exposure and the swap; the undone copy went with the swap.
        assert_eq!(e.core.document.edit.history().steps().0.len(), 2);
    }

    #[test]
    fn before_starts_as_the_photo_was_and_can_be_set_from_history() {
        let mut e = editor();
        // No settings copied to it: the photo's starting settings, framed as the edit.
        let start = e.core.document.edit.recipe().clone();
        for value in [0.5, 1.] {
            let before = e.core.document.edit.recipe().clone();
            e.core.document.edit.setup_mut().exposure = value;
            e.commit_edit(before, None);
        }
        e.core
            .document
            .edit
            .setup_mut()
            .set_auto_straighten(Some(2.));
        assert_eq!(e.before_settings().exposure, start.exposure);
        assert_eq!(e.before_settings().straighten, 2.);
        // Framed as the edit, Before's angle is Auto's as the edit's is, so copying
        // Before to After keeps it Auto.
        assert_eq!(
            e.before_settings().auto_straighten(),
            e.core.document.edit.recipe().auto_straighten()
        );
        // Copy History Step Settings to Before, from the first step.
        let edit = e.core.document.edit.recipe().clone();
        e.before_from_history(e.core.document.edit.history().steps().0[0].at());
        assert_eq!(e.before_settings().exposure, 0.5);
        // The edit and History stay where they were.
        assert_eq!(*e.core.document.edit.recipe(), edit);
        assert_eq!(e.core.document.edit.history().steps().1, 2);
        // Before belongs to the open photo.
        e.core.document.reset(None);
        assert!(e.core.document.before.is_none());
    }

    #[test]
    fn edits_reach_after_only_and_do_not_render_before_again() {
        let mut e = editor();
        e.core.document.set_image(photo());
        e.view.viewport = Vec2::new(120., 80.);
        e.set_compare(Compare::SideBySide(Axis::LeftRight));
        e.schedule();
        // A Before render still running gives way to the edit's, and is asked for
        // again behind it.
        assert!(e.preview.before.task.is_running());
        let running = e.preview.before.task.id();
        e.core.document.edit.setup_mut().exposure = 0.5;
        e.schedule();
        assert!(e.preview.before.task.id() > running);
        assert!(e.preview.before.submitted.is_some());
        // Once Before has rendered, edits leave it alone.
        let rendered = e.preview.before.task.id();
        e.preview.before.task.finish(rendered);
        let shown = e.before_settings();
        // Edits change After alone; Before is neither changed nor rendered again.
        e.core.document.edit.setup_mut().exposure = 1.;
        e.core.document.edit.setup_mut().contrast = 0.4;
        e.schedule();
        assert_eq!(e.before_settings(), shown);
        assert_eq!(e.preview.before.task.id(), rendered);
        // A crop changes what both sides frame: Before follows it, a hovered
        // preset's too.
        e.core.presets.preview = Some(Recipe {
            crop: [0.1, 0.3, 0.6, 0.9],
            ..Default::default()
        });
        assert_eq!(e.before_settings().crop, [0.1, 0.3, 0.6, 0.9]);
        e.core.presets.preview = None;
        e.core.document.edit.setup_mut().crop = [0.2, 0.2, 0.8, 0.8];
        e.schedule();
        assert_eq!(e.before_settings().crop, e.core.document.edit.recipe().crop);
        assert_eq!(e.before_settings().exposure, shown.exposure);
        assert!(e.preview.before.task.id() > rendered);
        // So does zooming in, which renders a 100% region of each.
        let reframed = e.preview.before.task.id();
        e.preview.before.task.finish(reframed);
        e.set_zoom(1.);
        assert!(e.preview.before.task.id() > reframed);
        assert!(matches!(
            e.preview.before.pending_mode,
            TextureMode::Region(_)
        ));
        // Back to the edit alone: Before's render is dropped, a lone 100% region too.
        e.preview.before.texture = None;
        e.preview.before.region = Some(Picture::presented(egui::TextureId::Managed(1), [1, 1]));
        e.preview.before.forget_job();
        e.set_compare(Compare::Off);
        e.schedule();
        assert!(e.preview.before.submitted.is_none());
        assert!(e.preview.before.region.is_none());
    }

    #[test]
    fn match_lens_profile_updates_before_display_without_affecting_transfers() {
        use crate::model::panels::{Panel, PanelState};

        let mut e = editor();
        e.core.document.set_image(photo());
        e.view.viewport = Vec2::new(120., 80.);
        e.core.document.edit.setup_mut().exposure = 0.8;
        e.core.document.edit.setup_mut().lens_profile = true;
        e.core.document.edit.setup_mut().lens_distortion = 1.3;
        e.core.document.edit.setup_mut().lens_vignetting = 0.7;
        e.core.document.edit.setup_mut().lens_ca = true;
        e.core.document.edit.setup_mut().lens_manual_distortion = 0.25;

        // Off by default (matches Lightroom Classic).
        assert!(!e.view.before_match_lens_profile);
        assert!(!e.before_settings().lens_profile);
        assert!(!e.render_modes().before_match_lens_profile);

        // Side by side: turning Match lens profile on updates Before and re-renders it.
        e.set_compare(Compare::SideBySide(Axis::LeftRight));
        e.schedule();
        let before_id = e.preview.before.task.id();
        e.preview.before.task.finish(before_id);

        e.toggle_before_match_lens_profile();
        assert!(e.view.before_match_lens_profile);
        assert!(e.render_modes().before_match_lens_profile);
        let matched = e.before_settings();
        assert!(matched.lens_profile);
        assert_eq!(matched.lens_distortion, 1.3);
        assert_eq!(matched.lens_vignetting, 0.7);
        assert!(matched.lens_ca);
        // Tone and manual lens distortion stay Before's own.
        assert_eq!(matched.exposure, 0.);
        assert_eq!(matched.lens_manual_distortion, 0.);
        assert!(e.preview.before.task.id() > before_id);

        // Editing After's tone leaves Before alone; changing After's lens profile re-renders Before.
        let matched_id = e.preview.before.task.id();
        e.preview.before.task.finish(matched_id);
        e.core.document.edit.setup_mut().exposure = 1.2;
        e.schedule();
        assert_eq!(e.preview.before.task.id(), matched_id);
        e.core.document.edit.setup_mut().lens_distortion = 0.6;
        e.schedule();
        assert_eq!(e.before_settings().lens_distortion, 0.6);
        assert!(e.preview.before.task.id() > matched_id);

        // Turning After's Lens Corrections panel off also turns off the matched profile on Before.
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::LensCorrections, PanelState::Off);
        assert!(!e.before_settings().lens_profile);
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::LensCorrections, PanelState::On);
        assert!(e.before_settings().lens_profile);

        // Copy Before to After still transfers Before's actual (unmatched) lens settings.
        e.transfer(Transfer::BeforeToAfter);
        assert!(!e.core.document.edit.recipe().lens_profile);
        assert_eq!(e.core.document.edit.recipe().exposure, 0.);

        // In Compare::Off, RenderModes does not flip on the toggle.
        e.set_compare(Compare::Off);
        assert!(!e.render_modes().before_match_lens_profile);
    }

    #[test]
    fn tools_work_on_the_edit_alone() {
        use crate::app::develop::state::Tool;
        let mut e = editor();
        e.view.set_tool(Tool::Mask);
        e.set_compare(Compare::Split(Axis::LeftRight));
        assert_eq!(e.view.tool(), Tool::None);
        // Opening a tool goes back to the edit alone, as in Lightroom.
        e.view.toggle(Tool::Remove);
        e.leave_compare_for_tools();
        assert_eq!(e.view.compare, Compare::Off);
        // Before alone keeps the tool, as it always has.
        e.set_compare(Compare::BeforeOnly);
        e.leave_compare_for_tools();
        assert_eq!(e.view.compare, Compare::BeforeOnly);
    }

    /// Reference View is for matching the edit to another photo: tools stay open
    /// going into it, and opening one keeps it.
    #[test]
    fn reference_view_keeps_the_tools() {
        use crate::app::develop::state::Tool;
        let mut e = editor();
        e.view.set_tool(Tool::Mask);
        e.open_reference_view();
        assert_eq!(e.view.tool(), Tool::Mask);
        e.view.toggle(Tool::Crop);
        e.leave_compare_for_tools();
        assert!(e.reference_view());
        assert_eq!(e.view.tool(), Tool::Crop);
        // Before beside the edit still closes it, as without the reference,
        // and leaves the reference's panel open.
        e.set_compare(Compare::SideBySide(Axis::LeftRight));
        assert_eq!(e.view.tool(), Tool::None);
        assert!(e.reference_view());
    }

    /// The reference's panel and what the photo's view shows are independent:
    /// opening or closing the panel leaves Before as it was, alone or beside
    /// the edit, and Before comes and goes, in any arrangement, leaving the
    /// panel as it was.
    #[test]
    fn the_reference_pane_and_before_are_independent() {
        let mut e = editor();
        for view in [
            Compare::BeforeOnly,
            Compare::SideBySide(Axis::LeftRight),
            Compare::Split(Axis::TopBottom),
        ] {
            e.set_compare(view);
            e.open_reference_view();
            assert_eq!(e.view.compare, view, "opening the panel kept {view:?}");
            e.set_compare(Compare::Off);
            assert!(e.reference_view(), "Before going left the panel open");
            e.set_compare(view);
            assert!(e.reference_view(), "{view:?} left the panel open");
            e.close_reference_view();
            assert_eq!(e.view.compare, view, "closing the panel kept {view:?}");
        }
    }

    /// Split top and bottom, each half is named on its own side of the photo:
    /// Before over the top, After under the bottom, in the row the split
    /// leaves there. Neither covers the other or the picture.
    #[test]
    fn a_top_and_bottom_split_names_after_under_the_photo() {
        let ctx = egui::Context::default();
        let a = area();
        let p = panes(Compare::Split(Axis::TopBottom), a);
        let before = p.before.expect("Before");
        assert_eq!(p.after.area.bottom(), a.bottom() - CAPTION_ROW);
        // Wide photos that fill their view across, and tall ones that fill
        // it down.
        for photo in [
            Rect::from_center_size(p.after.area.center(), Vec2::new(1000., 300.)),
            Rect::from_center_size(p.after.area.center(), Vec2::new(400., 560.)),
        ] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 700.))),
                    ..Default::default()
                },
                |ui| {
                    let backdrop = crate::app::view::backdrop::Backdrop::Default;
                    caption(ui, backdrop, photo, before, "Before");
                    caption(ui, backdrop, photo, p.after, "After");
                },
            );
            output.textures_delta.clear();
            let text = |name: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == name => {
                            Some((t.visual_bounding_rect(), s.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{name}"))
            };
            let (b, b_clip) = text("Before");
            let (after, a_clip) = text("After");
            assert!(b.bottom() <= photo.top(), "{b:?} over {photo:?}");
            assert!(after.top() >= photo.bottom(), "{after:?} under {photo:?}");
            assert!(after.bottom() <= a.bottom(), "{after:?} in {a:?}");
            assert!(b_clip.contains_rect(b) && a_clip.contains_rect(after));
            assert!(
                a_clip.intersect(photo).height() <= 0.,
                "After's caption is clear of it"
            );
        }
    }

    /// A layout flipped by hand that a refit makes the best one is no longer
    /// flipped: it is the fitted one, so flipping it shows the other way at
    /// once.
    #[test]
    fn a_flip_a_refit_makes_the_best_one_is_the_fitted_one() {
        let key = |viewport| FitKey {
            keeps: None,
            beside: None,
            sizes: [[0; 2]; 2],
            viewport,
        };
        let mut f = Fitted::default();
        f.fit(key([1600, 900]), || Axis::LeftRight);
        f.choose(true);
        assert_eq!(f.axis(), Axis::TopBottom);
        // Narrowed: top and bottom fits now.
        assert_eq!(f.fit(key([600, 900]), || Axis::TopBottom), Axis::TopBottom);
        assert_eq!(f.chosen, None);
        f.choose(f.chosen.is_none());
        assert_eq!(f.axis(), Axis::LeftRight);
    }

    /// A side whose render is still running holds something: dropped from
    /// the screen, the render is cancelled, not uploaded.
    #[test]
    fn a_side_waiting_for_its_render_holds_it() {
        let mut shown = SidePreview::default();
        shown.task.start();
        shown.forget_job();
        assert!(shown.holds_anything());
    }
}

#[cfg(test)]
#[path = "before_after_editor_tests.rs"]
mod editor_tests;
