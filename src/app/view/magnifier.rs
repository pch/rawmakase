//! The magnifier, Aperture's loupe (named apart from Lightroom's Loupe view, the
//! Library's single photo): a lens that follows the pointer over the photo in
//! Develop or the Library's Loupe and shows what is under it at 100% or more, so
//! focus and noise can be checked without zooming in and losing the framing. It
//! works at any zoom; its level is in image pixels, not relative to the view's.
//! Shift+Z or the toolbar shows or hides it. While it is on, a small lens rides
//! beside the pointer wherever the lens itself isn't shown, so turning it on
//! away from the photo visibly does something. The toolbar's
//! menu, or the wheel over the photo at Fit, sets its level (zoomed in, the wheel
//! pans). It renders in its own lane of the
//! renderer: only a region a little larger than the circle, at full resolution, so
//! small pointer moves need no new render. Until that render lands, the fitted
//! preview is magnified in its place.
use crate::app::Editor;
use crate::app::develop::state::Picture;
use crate::app::ui::design::text;
use crate::rendered::ClipOverlay;
use crate::{camera_data::CameraImage, develop::Geometry, model::recipe::Recipe};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::{path::PathBuf, sync::Arc};

/// Screen pixels per image pixel the magnifier offers, as its menu names them (1×
/// is 100%, whatever the view's zoom); the wheel steps through them.
const LEVELS: [(f32, &str); 3] = [(1., "1×"), (2., "2×"), (4., "4×")];
/// The toolbar's loupe control: its button, and its level menu naming the level
/// or, short of room, a chevron alone.
const BUTTON_WIDTH: f32 = 32.;
const LEVEL_WIDTH: f32 = 44.;
const LEVEL_NARROW_WIDTH: f32 = 22.;
pub(in crate::app) const CONTROLS_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_WIDTH;
pub(in crate::app) const CONTROLS_NARROW_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_NARROW_WIDTH;
/// The circle's diameter, in points.
const DIAMETER: f32 = 240.;
/// The rendered region is this much wider than the circle shows, so the pointer can
/// move a little before another render is needed.
const MARGIN: f32 = 1.6;

/// Whether the magnifier is shown, and at what level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Magnifier {
    pub(in crate::app) on: bool,
    /// Index into `LEVELS`.
    level: usize,
    /// Wheel notches scrolled towards the next level.
    wheel: f32,
    /// Turned on since the photo views last drew: the cue waits a frame, until
    /// they have shown whether the lens is out under the pointer.
    fresh: bool,
}
impl Default for Magnifier {
    fn default() -> Self {
        Self {
            on: false,
            level: 0,
            wheel: 0.,
            fresh: false,
        }
    }
}
impl Magnifier {
    pub(in crate::app) fn level(&self) -> f32 {
        LEVELS[self.level].0
    }
    /// The wheel over the photo this frame steps the level.
    pub(in crate::app) fn read_wheel(&mut self, ui: &egui::Ui) {
        let lines: f32 = ui
            .input(crate::app::develop::tools::brush_scroll::Scroll::read)
            .iter()
            .map(|s| s.lines)
            .sum();
        if lines != 0. {
            self.scroll(lines);
        }
    }
    /// A wheel scroll of `lines` notches: a whole notch either way steps the level.
    fn scroll(&mut self, lines: f32) {
        self.wheel += lines;
        if self.wheel >= 1. {
            self.level = (self.level + 1).min(LEVELS.len() - 1);
            self.wheel = 0.;
        } else if self.wheel <= -1. {
            self.level = self.level.saturating_sub(1);
            self.wheel = 0.;
        }
    }
}

/// What the magnifier was last rendered with: the same job is not rendered again.
#[derive(Clone)]
struct MagnifierJob {
    image: Arc<CameraImage>,
    recipe: Recipe,
    measure_crop: Option<crate::develop::MeasureCrop>,
    /// The AI Denoise source the render captured: a newer result renders again.
    ai: Option<crate::develop::AiSource>,
    region: [u32; 4],
    monitor: Option<PathBuf>,
    clipping: ClipOverlay,
    filters_gen: u64,
}
impl PartialEq for MagnifierJob {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.image, &other.image)
            && self.recipe == other.recipe
            && self.measure_crop == other.measure_crop
            && self.ai == other.ai
            && self.region == other.region
            && self.monitor == other.monitor
            && self.clipping == other.clipping
            && self.filters_gen == other.filters_gen
    }
}

/// The magnifier's render: its own task and texture, like Before's.
#[derive(Default)]
pub(in crate::app) struct MagnifierPreview {
    pub(in crate::app) task: crate::app::task::Task,
    /// The last render, and the region of the photo it shows.
    pub(in crate::app) texture: Option<Picture>,
    shown: Option<[u32; 4]>,
    pending: Option<[u32; 4]>,
    submitted: Option<MagnifierJob>,
}
impl MagnifierPreview {
    /// Drops what the magnifier showed, e.g. when the photo changes.
    pub(in crate::app) fn clear(&mut self) {
        self.task.invalidate();
        self.texture = None;
        self.shown = None;
        self.submitted = None;
    }
}

/// The width of the loupe's body around the glass, its heel's corner radius and
/// its charcoal.
const BEZEL: f32 = 11.;
const HEEL_CORNER: f32 = 12.;
const BODY: Color32 = Color32::from_rgb(44, 44, 45);

/// A ring between `inner` and `outer` around `centre`, colored per vertex: `color`
/// of the angle (0 at the top, clockwise) and of the edge, outer or not.
fn ring(
    painter: &egui::Painter,
    centre: Pos2,
    inner: f32,
    outer: f32,
    color: impl Fn(f32, bool) -> Color32,
) {
    const SEGMENTS: u32 = 128;
    let mut mesh = egui::Mesh::default();
    for i in 0..=SEGMENTS {
        let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let d = Vec2::new(a.sin(), -a.cos());
        mesh.colored_vertex(centre + d * inner, color(a, false));
        mesh.colored_vertex(centre + d * outer, color(a, true));
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(mesh);
}

/// Aperture's loupe, as a tribute: a flat charcoal body, round but for its
/// squared bottom-right heel, holding the glass of `radius` at `centre`. Drawn
/// under the glass.
fn paint_body(painter: &egui::Painter, centre: Pos2, radius: f32) {
    let outer = radius + BEZEL;
    let heel = Rect::from_min_max(centre, centre + Vec2::splat(outer));
    let corner = egui::CornerRadius {
        se: HEEL_CORNER as u8,
        ..Default::default()
    };
    // A soft shadow under the whole body, a little below it.
    for k in 0..10 {
        let grow = k as f32 * 1.5;
        let shade = Color32::from_black_alpha(12 - k);
        let below = Vec2::new(0., 6.);
        painter.circle_filled(centre + below, outer + grow, shade);
        painter.rect_filled(
            heel.translate(below).expand(grow),
            egui::CornerRadius {
                se: (HEEL_CORNER + grow) as u8,
                ..Default::default()
            },
            shade,
        );
    }
    painter.circle_filled(centre, outer, BODY);
    painter.rect_filled(heel, corner, BODY);
}

/// The glass's rim, its depth, the level in the heel as the toolbar names it
/// ("2× ▾") and the resize grip in its corner, drawn over the glass.
fn paint_trim(painter: &egui::Painter, centre: Pos2, radius: f32, level: f32) {
    let outer = radius + BEZEL;
    // The glass sits below the body: shade fading in towards its rim.
    ring(painter, centre, radius - 10., radius, |_, edge| {
        Color32::from_black_alpha(if edge { 80 } else { 0 })
    });
    painter.circle_stroke(
        centre,
        radius + 0.5,
        Stroke::new(1.5, Color32::from_gray(22)),
    );
    let corner = centre + Vec2::splat(outer);
    let ink = Color32::from_gray(185);
    painter.text(
        corner - Vec2::new(30., 13.),
        egui::Align2::RIGHT_CENTER,
        format!("{level:.0}× ▾"),
        egui::FontId::proportional(text::SMALL),
        ink,
    );
    // Three parallel diagonals nested into the corner, shorter towards it.
    for d in [17., 12.5, 8.] {
        painter.line_segment(
            [corner - Vec2::new(d, 5.), corner - Vec2::new(5., d)],
            Stroke::new(1.2, Color32::from_gray(125)),
        );
    }
}

/// The region of a photo `size` image pixels wide and high to render for a circle
/// showing `visible` image pixels across around `centre`: `MARGIN` times wider,
/// moved in steps of a quarter of `visible` so that it changes only once the pointer
/// has moved that far, and kept inside the photo.
fn region_around(centre: [f32; 2], visible: f32, size: [u32; 2]) -> [u32; 4] {
    let step = (visible / 4.).max(1.);
    let side = |len: u32| ((visible * MARGIN).ceil() as u32).clamp(1, len);
    let (w, h) = (side(size[0]), side(size[1]));
    let origin = |c: f32, side: u32, len: u32| {
        let snapped = (c / step).round() * step;
        (snapped - side as f32 / 2.)
            .round()
            .clamp(0., (len - side) as f32) as u32
    };
    [
        origin(centre[0], w, size[0]),
        origin(centre[1], h, size[1]),
        w,
        h,
    ]
}

/// Where the lens looks: the image pixel under its centre, in a photo of `size`
/// image pixels shown at `rect`, kept far enough in that the lens shows only the
/// photo, and how many image pixels a point inside it spans (`k`).
pub(in crate::app) struct Aim {
    pub(in crate::app) centre: [f32; 2],
    k: f32,
    visible: f32,
}
impl Aim {
    /// None when the photo is smaller than the lens at `level`.
    pub(in crate::app) fn new(
        pos: Pos2,
        rect: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
    ) -> Option<Self> {
        let k = ppp / level;
        let visible = DIAMETER * k;
        if visible >= size[0].min(size[1]) as f32 {
            return None;
        }
        let half = visible / 2.;
        let centre = [
            ((pos.x - rect.left()) / rect.width() * size[0] as f32)
                .clamp(half, size[0] as f32 - half),
            ((pos.y - rect.top()) / rect.height() * size[1] as f32)
                .clamp(half, size[1] as f32 - half),
        ];
        Some(Self { centre, k, visible })
    }
    /// The region to render or read for it; see `region_around`.
    pub(in crate::app) fn region(&self, size: [u32; 2]) -> [u32; 4] {
        region_around(self.centre, self.visible, size)
    }
    /// Whether region `[x, y, w, h]`, in image pixels, covers the whole lens.
    fn covered_by(&self, [x, y, w, h]: [f32; 4]) -> bool {
        let half = self.visible / 2.;
        self.centre[0] - half >= x
            && self.centre[1] - half >= y
            && self.centre[0] + half <= x + w
            && self.centre[1] + half <= y + h
    }
}

/// Marks this frame as one the cue beside the pointer stays away in: the lens
/// itself shows, or the photo view keeps the pointer for something else (a
/// tool, Before/After, a drag that pans), where the cue would only get in the
/// way.
pub(in crate::app) fn hide_cue(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("magnifier-cue-hidden"), frame));
}
pub(in crate::app) fn cue_hidden_this_frame(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(egui::Id::new("magnifier-cue-hidden"))) == Some(frame)
}

/// The cue beside the pointer: the loupe in miniature, its charcoal body and
/// squared heel around a glass with a glint, to the right of the pointer's
/// arrow and level with it: in the hovered control's own row, clear of the
/// tooltips that open above it (the photo toolbar's) or below it.
fn paint_cue(ctx: &egui::Context, pointer: Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("magnifier-cue"),
    ));
    let radius = 8.;
    let outer = radius + 3.5;
    let centre = pointer + Vec2::new(30., 6.);
    let heel = Rect::from_min_max(centre, centre + Vec2::splat(outer));
    let heel_corner = egui::CornerRadius {
        se: 4,
        ..Default::default()
    };
    let below = Vec2::new(0., 1.5);
    let shade = Color32::from_black_alpha(90);
    painter.circle_filled(centre + below, outer + 1., shade);
    painter.rect_filled(heel.translate(below).expand(1.), heel_corner, shade);
    painter.circle_filled(centre, outer, BODY);
    painter.rect_filled(heel, heel_corner, BODY);
    painter.circle_filled(centre, radius, Color32::from_gray(150));
    painter.circle_stroke(centre, radius, Stroke::new(1., Color32::from_gray(22)));
    // A glint across the glass's upper left.
    let glint = Rect::from_center_size(centre + Vec2::new(-2.5, -2.5), Vec2::new(5., 3.));
    painter.add(egui::Shape::ellipse_filled(
        glint.center(),
        glint.size() / 2.,
        Color32::from_white_alpha(170),
    ));
}

/// Draws the lens at `pos`, aimed by `aim` at `level`: the `sharp` region (its
/// texture and `[x, y, w, h]` in image pixels) when it covers the lens, the whole
/// `fitted` preview of the photo of `size` image pixels meanwhile; then its bezel.
pub(in crate::app) fn paint_lens(
    ui: &egui::Ui,
    pos: Pos2,
    aim: &Aim,
    level: f32,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<egui::TextureId>,
    size: [u32; 2],
) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("magnifier"),
    ));
    let radius = DIAMETER / 2.;
    let palette = crate::app::ui::theme::palette(ui.ctx());
    paint_body(&painter, pos, radius);
    painter.circle_filled(pos, radius, palette.photo_backdrop());
    let source = sharp
        .filter(|(_, r)| aim.covered_by(*r))
        .or_else(|| fitted.map(|t| (t, [0., 0., size[0] as f32, size[1] as f32])));
    if let Some((texture, [x, y, w, h])) = source {
        let (centre, k) = (aim.centre, aim.k);
        let uv = |d: Vec2| Pos2::new((centre[0] + d.x * k - x) / w, (centre[1] + d.y * k - y) / h);
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: uv(Vec2::ZERO),
            color: Color32::WHITE,
        });
        const SEGMENTS: u32 = 96;
        for i in 0..=SEGMENTS {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            let d = Vec2::angled(a) * radius;
            mesh.vertices.push(egui::epaint::Vertex {
                pos: pos + d,
                uv: uv(d),
                color: Color32::WHITE,
            });
            if i > 0 {
                mesh.add_triangle(0, i, i + 1);
            }
        }
        painter.add(mesh);
    }
    paint_trim(&painter, pos, radius, level);
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    hide_cue(ui.ctx());
}

impl Editor {
    /// The toolbar's loupe control, one split button as Before's is, and as
    /// Aperture's loupe carries its level: the loupe shows or hides the
    /// magnifier, the drop-down joined to it sets the level, which it names when
    /// `wide`. Choosing a level shows the magnifier. Both parts are disabled when
    /// there is nothing to magnify. Laid out right to left.
    pub(in crate::app) fn magnifier_controls(
        &mut self,
        ui: &mut egui::Ui,
        wide: bool,
        height: f32,
    ) {
        use crate::app::ui::design::Tone;
        use crate::app::ui::icons::{self, Icon};
        use crate::app::ui::widgets::{Joined, menu_item, named, toolbar_segment};
        let level = self.view.magnifier.level;
        let blocked = self.magnifier_blocked();
        let usable = blocked.is_none();
        let why = blocked.unwrap_or_default();
        let on = usable && self.view.magnifier.on;
        let palette = crate::app::ui::theme::palette(ui.ctx());
        // As `toolbar_segment` tints its own text and icons.
        let ink = |r: &egui::Response| {
            palette.tone(if !usable {
                Tone::OUTLINE_STRONG
            } else if r.hovered() {
                Tone::STRONG
            } else {
                Tone::LABEL
            })
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 1.;
            // The drop-down, on the right: the level and a chevron, or short of
            // room the chevron alone, as Before's.
            let width = if wide {
                LEVEL_WIDTH
            } else {
                LEVEL_NARROW_WIDTH
            };
            let size = Vec2::new(width, height);
            let menu = toolbar_segment(ui, "", size, false, usable, 0, Joined::Right);
            let color = ink(&menu);
            let chevron = if wide {
                ui.painter().text(
                    menu.rect.center() - Vec2::new(6., 0.),
                    egui::Align2::CENTER_CENTER,
                    LEVELS[level].1,
                    egui::FontId::proportional(text::LABEL),
                    color,
                );
                Pos2::new(menu.rect.right() - 10., menu.rect.center().y)
            } else {
                menu.rect.center()
            };
            icons::paint_at(ui.painter(), Icon::ChevronDown, chevron, 11., color);
            // Its label is painted, so `toolbar_segment` gave it no role.
            menu.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, usable, "Magnifier level")
            });
            let menu = named(menu, "Magnifier level");
            if usable {
                let menu = menu.on_hover_text(format!("Magnifier level: {}", LEVELS[level].1));
                egui::Popup::menu(&menu).show(|ui| {
                    crate::app::ui::widgets::menu_width(ui, 120.);
                    ui.spacing_mut().item_spacing.y = 0.;
                    for (i, (_, name)) in LEVELS.iter().enumerate() {
                        // Its percentage in the shortcut's column, as the zoom's.
                        let percent = format!("{:.0}%", LEVELS[i].0 * 100.);
                        if menu_item(ui, name, &percent, true, i == level) {
                            self.view.magnifier.level = i;
                            if !self.view.magnifier.on {
                                self.toggle_magnifier();
                            }
                            ui.close();
                        }
                    }
                });
            } else {
                menu.on_hover_text(why);
            }
            let size = Vec2::new(BUTTON_WIDTH, height);
            // The magnifying glass, as before the split button.
            let button = toolbar_segment(ui, "", size, on, usable, 4, Joined::Left);
            button.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, usable, on, "Magnifier")
            });
            let button = named(button, "Magnifier");
            if !usable {
                button.on_hover_text(why);
            } else if button
                .on_hover_text("Magnifier: enlarge the photo under the pointer · Shift+Z")
                .clicked()
            {
                self.toggle_magnifier();
            }
        });
    }
    /// Why the magnifier can't be used now, if it can't: it reads full-resolution
    /// pixels (the edit's, or in the Library's Loupe the file's or an offline RAW's
    /// 1:1 preview), at any zoom.
    pub(in crate::app) fn magnifier_blocked(&self) -> Option<&'static str> {
        // The Loupe's own view magnifies the file, or an offline RAW's 1:1 preview.
        let nothing = self.core.module == crate::app::Module::Library
            && self.library_host_ref().is_some_and(|l| {
                l.loupe_open() && l.loupe_develops().is_none() && !l.loupe_zoomable()
            });
        nothing.then_some("Offline, with no 1:1 preview to magnify")
    }
    /// Shift+Z: shows or hides the magnifier, while it can be used.
    pub(in crate::app) fn toggle_magnifier(&mut self) {
        if self.magnifier_blocked().is_some() {
            return;
        }
        let magnifier = &mut self.view.magnifier;
        magnifier.on = !magnifier.on;
        magnifier.fresh = magnifier.on;
        if !magnifier.on {
            self.preview.magnifier.clear();
        }
    }
    /// Once a frame, after the photo views: while the magnifier is on, a small
    /// lens beside the pointer wherever the lens itself isn't drawn, in the
    /// views it works in (Develop and the Library's Loupe) and not over a
    /// dialog, so a key or button pressed away from the photo visibly does
    /// something. Not where the photo view keeps the pointer for something
    /// else (see [`hide_cue`]).
    pub(in crate::app) fn magnifier_cue(&mut self, ctx: &egui::Context) {
        let magnifier = &mut self.view.magnifier;
        if !magnifier.on {
            return;
        }
        if std::mem::take(&mut magnifier.fresh) {
            ctx.request_repaint();
            return;
        }
        let in_view = match self.core.module {
            crate::app::Module::Develop => true,
            crate::app::Module::Library => self.library_host_ref().is_some_and(|l| l.loupe_open()),
        };
        if !in_view
            || self.magnifier_blocked().is_some()
            || self.workspace_modal()
            || cue_hidden_this_frame(ctx)
        {
            return;
        }
        if let Some(pointer) = ctx.pointer_latest_pos() {
            paint_cue(ctx, pointer);
        }
    }
    /// Draws the magnifier over the photo at `rect` (the whole photo's place,
    /// beyond the view when zoomed in), when it is on and the pointer is over the
    /// photo, and asks for its region.
    pub(in crate::app) fn magnifier_ui(&mut self, ui: &egui::Ui, hover: Option<Pos2>, rect: Rect) {
        let Some(pos) = hover.filter(|p| rect.contains(*p)) else {
            return;
        };
        let Some(image) = self.core.document.full().cloned() else {
            return;
        };
        let recipe = self.effective_recipe();
        let g = Geometry::new(&image, &recipe, 0);
        let size = [g.width, g.height];
        // Zoomed in, the wheel pans instead.
        if !self.view.zoom.on {
            self.view.magnifier.read_wheel(ui);
        }
        let level = self.view.magnifier.level();
        let Some(aim) = Aim::new(pos, rect, size, level, ui.ctx().pixels_per_point()) else {
            return;
        };
        // As a 100% region of the edit is rendered.
        let max_edge = self.render_edges(&g).fit;
        self.schedule_magnifier(image, recipe, aim.region(size), max_edge);
        let magnifier = &self.preview.magnifier;
        let sharp = magnifier
            .texture
            .as_ref()
            .zip(magnifier.shown)
            .map(|(t, r)| (t.id(), r.map(|v| v as f32)));
        let fitted = self.preview.texture.as_ref().map(|t| t.id());
        paint_lens(ui, pos, &aim, level, sharp, fitted, size);
    }
    /// Renders the magnifier's region, unless that job is already rendered or on
    /// its way.
    fn schedule_magnifier(
        &mut self,
        image: Arc<CameraImage>,
        recipe: Recipe,
        region: [u32; 4],
        max_edge: u32,
    ) {
        // Switched-off panels left out, as the edit's.
        let recipe = if recipe.panels.all_on() {
            recipe
        } else {
            recipe.as_rendered().into_owned()
        };
        let ai = self.shown_ai_source(&image, &recipe.ai_denoise);
        let measure_crop = self.measure_crop(&recipe);
        let filters_gen = self.core.extensions.filters.generation();
        let job = MagnifierJob {
            image,
            recipe,
            measure_crop,
            ai,
            region,
            monitor: self.view.display_profile(),
            clipping: self.view.clipping.overlay(),
            filters_gen,
        };
        if self.preview.magnifier.submitted.as_ref() == Some(&job) {
            return;
        }
        let filters = self.core.extensions.filters.resolve(&job.recipe);
        let magnifier = &mut self.preview.magnifier;
        let (id, cancel) = magnifier.task.start();
        magnifier.pending = Some(region);
        magnifier.submitted = Some(job.clone());
        self.core.renderer.submit(crate::app::worker::RenderJob {
            id,
            pane: crate::app::worker::Pane::Magnifier,
            image: job.image,
            max_edge,
            cancel,
            recipe: job.recipe,
            region: Some(region),
            monitor: job.monitor,
            clipping: job.clipping,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: crate::app::worker::Overlay::None,
            ai: job.ai,
            hdr: None,
            measure_crop: job.measure_crop,
            filters,
        });
    }
    /// A magnifier render arrived.
    pub(in crate::app) fn magnifier_rendered(
        &mut self,
        ctx: &egui::Context,
        preview: crate::app::worker::PreviewSurface,
        stage: crate::app::worker::RenderStage,
        task: u64,
    ) {
        match preview {
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image, display_rgb, ..
            } => {
                let size = [image.width as usize, image.height as usize];
                let image = egui::ColorImage::from_rgb(size, &display_rgb);
                Picture::upload(&mut self.preview.magnifier.texture, ctx, "magnifier", image);
            }
            crate::app::worker::PreviewSurface::GpuLease { sdr, .. } => {
                if let Some((id, size)) = self.presentation.present_lease(&sdr) {
                    self.preview.magnifier.texture =
                        Some(Picture::presented_lease(id, size, sdr, None));
                }
            }
            crate::app::worker::PreviewSurface::ReadbackRgba8 {
                width,
                height,
                rgba,
            } => {
                let size = [width as usize, height as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Picture::upload(&mut self.preview.magnifier.texture, ctx, "magnifier", image);
            }
        }
        let magnifier = &mut self.preview.magnifier;
        magnifier.shown = magnifier.pending;
        if stage != crate::app::worker::RenderStage::Draft {
            magnifier.task.finish(task);
        }
    }
    /// An edit is about to render: a magnifier render still running would hold it up
    /// on the renderer's one thread, so it is cancelled and asked for again behind it.
    pub(in crate::app) fn yield_magnifier(&mut self) {
        let magnifier = &mut self.preview.magnifier;
        if magnifier.task.is_running() {
            magnifier.task.invalidate();
            magnifier.submitted = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::develop::state::Tool;
    use crate::camera_data::Metadata;

    /// An editor in Develop with an 800-pixel square photo open, its preview
    /// drawn.
    fn developing(ctx: &egui::Context) -> Editor {
        let mut editor = Editor::with_context(
            ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 800,
            pixels: vec![[0.2; 3]; 640_000].into(),
            metadata: Metadata {
                width: 800,
                height: 800,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        editor.core.document.set_image(image);
        editor.core.module = crate::app::Module::Develop;
        editor.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([200, 200], Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        editor
    }

    /// Hovering the fitted photo with the magnifier on renders the region under it
    /// in the magnifier's lane, which then covers the circle; zoomed in it does
    /// the same, and off nothing is asked for.
    #[test]
    fn hovering_renders_the_region_under_the_magnifier() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        // Time goes on from frame to frame, so the glide into a zoom ends.
        let started = std::time::Instant::now();
        let frame_sized = |editor: &mut Editor, events: Vec<egui::Event>, side: f32| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(side))),
                    events,
                    time: Some(started.elapsed().as_secs_f64()),
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
        };
        let frame = |editor: &mut Editor, events| frame_sized(editor, events, 200.);
        let hover = || vec![egui::Event::PointerMoved(Pos2::new(100., 100.))];
        frame(&mut editor, hover());
        assert!(editor.preview.magnifier.submitted.is_none());

        editor.toggle_magnifier();
        // Frames go on while the pointer rests, as in the app: the edit's own render
        // goes first, and the magnifier asks again behind it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while editor.preview.magnifier.shown.is_none() && std::time::Instant::now() < deadline {
            frame(&mut editor, hover());
            std::thread::sleep(std::time::Duration::from_millis(20));
            editor.events(&ctx);
        }
        let asked = editor.preview.magnifier.submitted.clone().expect("a job");
        // 240 points across at 100%, with its margin, around the middle snapped to
        // steps of 60 pixels.
        assert_eq!(asked.region, [228, 228, 384, 384]);
        assert!(editor.preview.magnifier.texture.is_some());
        assert_eq!(editor.preview.magnifier.shown, Some(asked.region));

        // A small move needs no new render.
        let id = editor.preview.magnifier.task.id();
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(Pos2::new(103., 102.))],
        );
        assert_eq!(editor.preview.magnifier.task.id(), id);

        // Zoomed in, the magnifier still asks for the region under the pointer,
        // once the zoom's glide has ended. In a window large enough that the
        // minimap leaves room beside it.
        editor.preview.magnifier.clear();
        editor.view.zoom.on = true;
        let centre = || vec![egui::Event::PointerMoved(Pos2::new(300., 300.))];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while editor.preview.magnifier.submitted.is_none() && std::time::Instant::now() < deadline {
            frame_sized(&mut editor, centre(), 600.);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(editor.preview.magnifier.submitted.is_some());

        // Off, what it showed is dropped.
        editor.toggle_magnifier();
        assert!(editor.preview.magnifier.texture.is_none());
    }

    /// Over the photo, the cue beside the pointer stays away while the lens
    /// shows, and while the lens is withheld because the view keeps the pointer
    /// for something else: a tool, Before/After or the camera's thumbnail.
    #[test]
    fn the_cue_stays_off_the_photo_while_a_tool_or_before_after_has_it() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.toggle_magnifier();
        let hidden = |editor: &mut Editor, at: Pos2| {
            let mut hidden = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                    hidden = cue_hidden_this_frame(ui.ctx());
                },
            );
            output.textures_delta.clear();
            hidden
        };
        let photo = Pos2::new(100., 100.);
        // The first frame lays the view out to be hovered.
        hidden(&mut editor, photo);
        assert!(hidden(&mut editor, photo), "the lens shows");
        editor.view.set_tool(Tool::Crop);
        assert!(hidden(&mut editor, photo), "Crop has the pointer");
        editor.view.set_tool(Tool::None);
        editor.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        hidden(&mut editor, photo);
        assert!(hidden(&mut editor, photo), "Before is shown");
        editor.view.compare = crate::app::develop::before_after::Compare::CameraThumbnail;
        hidden(&mut editor, photo);
        assert!(
            hidden(&mut editor, photo),
            "the camera's thumbnail is shown"
        );
        editor.view.compare = crate::app::develop::before_after::Compare::Off;
        // Away from the view, it shows.
        assert!(!hidden(&mut editor, Pos2::new(500., 500.)));
    }

    /// Zoomed in, Shift+Z or the button still turns the magnifier on and off.
    #[test]
    fn the_magnifier_turns_on_zoomed_in() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.view.zoom.on = true;
        assert_eq!(editor.magnifier_blocked(), None);
        editor.toggle_magnifier();
        assert!(editor.view.magnifier.on);
        editor.toggle_magnifier();
        assert!(!editor.view.magnifier.on);
    }

    /// While the magnifier is on, a small lens rides beside the pointer: from
    /// the frame after it is turned on, for as long as it stays on, and in
    /// Develop, not the Library's grid. Off, it goes at once.
    #[test]
    fn the_magnifier_cues_beside_the_pointer_while_on() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.core.module = crate::app::Module::Develop;
        // Only the cue draws circles in these frames.
        let cue_shapes = |editor: &mut Editor, time: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(Pos2::new(50., 50.))],
                    ..Default::default()
                },
                |ui| editor.magnifier_cue(ui.ctx()),
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::Shape::Circle(_)))
                .count()
        };
        assert_eq!(cue_shapes(&mut editor, 0.), 0);
        editor.toggle_magnifier();
        // The frame it is turned on in waits; the next shows it, and it stays.
        assert_eq!(cue_shapes(&mut editor, 0.1), 0);
        assert!(cue_shapes(&mut editor, 0.2) > 0);
        assert!(cue_shapes(&mut editor, 10.) > 0);
        // Not in the Library's grid, where there is no photo to magnify.
        editor.core.module = crate::app::Module::Library;
        assert_eq!(cue_shapes(&mut editor, 10.1), 0);
        editor.core.module = crate::app::Module::Develop;
        assert!(cue_shapes(&mut editor, 10.2) > 0);

        editor.toggle_magnifier();
        assert_eq!(cue_shapes(&mut editor, 10.3), 0);
    }

    /// The cue beside the pointer over the toolbar's magnifier control, on.
    #[test]
    fn shots_magnifier_cue() {
        crate::app::ui::shots::shot_clicking(
            "magnifier_cue",
            Vec2::new(700., 120.),
            &[],
            Some("Magnifier"),
            |e, _| {
                e.core.module = crate::app::Module::Develop;
                e.toggle_magnifier();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 684., |ui| {
                    ui.set_height(104.);
                    e.toolbar(ui);
                });
                e.magnifier_cue(ctx);
            },
        );
    }

    /// The region is wider than the circle, stays put for small moves, and stays
    /// inside the photo.
    #[test]
    fn region_follows_the_pointer_in_steps() {
        let size = [6000, 4000];
        let r = region_around([3000., 2000.], 400., size);
        assert_eq!(r[2], 640);
        assert!(r[0] as f32 <= 3000. - 200. && (r[0] + r[2]) as f32 >= 3000. + 200.);
        assert_eq!(region_around([3040., 2030.], 400., size), r);
        assert_ne!(region_around([3060., 2000.], 400., size), r);
        let corner = region_around([10., 10.], 400., size);
        assert_eq!([corner[0], corner[1]], [0, 0]);
        let far = region_around([5999., 3999.], 400., size);
        assert_eq!([far[0] + far[2], far[1] + far[3]], size);
    }
}

#[cfg(test)]
#[path = "magnifier_editor_tests.rs"]
mod editor_tests;
