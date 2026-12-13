//! The magnifier, Aperture's loupe (named apart from Lightroom's Loupe view, the
//! Library's single photo): a lens over the photo in Develop or the Library's
//! Loupe that shows what is under it at 100% or more, so focus and noise can be
//! checked without zooming in and losing the framing. It works at any zoom; its
//! level is in image pixels, not relative to the view's, but while its menu's
//! Adapt to Zoom Changes is on, as it is by default, a change of the view's
//! zoom raises it to magnify the view at least twice: zoomed in to 150%, a lens
//! set to 1× shows 4×. A level then chosen by the wheel or the menu is kept,
//! higher or lower, until the zoom changes again. Shift+Z or the toolbar shows
//! or hides it.
//!
//! Its menu offers three modes ([`Mode`]). By default, Follow Pointer, the
//! glass rides beside the pointer, above and to its right or on another side
//! where the window hasn't room, and shows what the pointer, drawn as a
//! crosshair, is on; while the magnifier is on, a small loupe rides beside the
//! pointer wherever the glass itself isn't shown, so turning it on away from
//! the photo visibly does something. With Stay in Place, the loupe is parked
//! in the view as Aperture's was, and stays there while sliders change the
//! edit under it and the photo pans under it. Dragging its body moves it, and
//! while it is held the glass widens to show the photo around it, with a
//! circle on what it will magnify when let go. The grip in its heel resizes
//! it, and the level in its heel opens the toolbar's menu. With Stay in
//! Place, Track Pointer, the parked loupe shows what the pointer is on, as
//! Aperture's Focus on Cursor did, and keeps showing it while the pointer is
//! off the photo or on the loupe.
//!
//! In the Library's Compare it shows each photo's 1:1 pixels, of its edit as
//! its 1:1 preview holds them (see `library::compare`); with focus linked, a
//! second lens over the other photo shows the same point of it, so two frames
//! of a burst can be checked for focus side by side. While a RAW's 1:1 preview
//! is still being built there, the lens shows the camera's embedded preview,
//! and a camera mark in the heel says it isn't the edit ([`CameraMark`]).
//!
//! Over Survey, the grid and the filmstrip (in the Library and in Develop),
//! the lens follows the pointer over the photo under it, and shows a stored
//! 1:1 preview, or a RAW's camera preview, without building one (see
//! `library::hover_lens`). There it is kept inside the window
//! ([`Placed::kept_in`]): the glass moves off the pointer near the window's
//! edge, and still shows what is under it.
//!
//! The toolbar's menu, or the wheel over the lens at any zoom, sets its level.
//! It renders in its own lane of the renderer: only a region a little larger
//! than the circle, at full resolution, so small moves need no new render.
//! Until that render lands, the fitted preview is magnified in its place.
use crate::app::Editor;
use crate::app::develop::state::Picture;
use crate::app::ui::design::text;
use crate::app::view::minimap::Corner;
use crate::rendered::ClipOverlay;
use crate::{camera_data::CameraImage, develop::Geometry, model::recipe::Recipe};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::{path::PathBuf, sync::Arc};

/// Screen pixels per image pixel the magnifier offers, as its menu names them (1×
/// is 100%, whatever the view's zoom); the wheel steps through them. 8× lets the
/// lens still magnify the view zoomed in to 400%, and on a small high-density
/// display, where 4× of an image pixel is little to see.
const LEVELS: [(f32, &str); 4] = [(1., "1×"), (2., "2×"), (4., "4×"), (8., "8×")];
/// How many times a change of zoom has the lens enlarge the view at least,
/// while Adapt to Zoom Changes is on: a lens no larger than the photo beside
/// it shows little new. Short
/// of it, the lens shows the first level that reaches it, or the top level when
/// none does.
const LEAST_MAGNIFICATION: f32 = 2.;
/// The toolbar's loupe control: its button, and its level menu naming the level
/// or, short of room, a chevron alone.
const BUTTON_WIDTH: f32 = 32.;
const LEVEL_WIDTH: f32 = 44.;
const LEVEL_NARROW_WIDTH: f32 = 22.;
pub(in crate::app) const CONTROLS_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_WIDTH;
pub(in crate::app) const CONTROLS_NARROW_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_NARROW_WIDTH;
/// The glass's diameter, in points, until the parked loupe's grip resizes it,
/// and how small and large the grip makes it.
const DIAMETER: f32 = 200.;
const LEAST_DIAMETER: f32 = 120.;
const MOST_DIAMETER: f32 = 640.;
/// How many times wider the parked loupe's glass shows the photo while it is
/// held, so where it is going can be seen.
const CONTEXT: f32 = 4.;
/// How far in from the view's corner the parked loupe sits until it is first
/// moved, as the minimap does in its corner.
const HOME_MARGIN: f32 = crate::app::ui::design::space::XL;
/// Seconds the glass takes to widen when the loupe is picked up, and to narrow
/// back to its level when it is let go.
const CONTEXT_TIME: f32 = 0.09;
/// The rendered region is this much wider than the circle shows, so the pointer can
/// move a little before another render is needed.
const MARGIN: f32 = 1.6;

/// Where the lens sits and what it shows, as the magnifier's menu offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Mode {
    /// Follow Pointer: the glass rides beside the pointer and shows what the
    /// pointer is on, so the glass never hides it.
    Follow,
    /// Stay in Place: the loupe is parked where it was put, as Aperture's
    /// was, and shows what is under it.
    Parked,
    /// Stay in Place, Track Pointer: the loupe is parked, and shows what the
    /// pointer is on, as Aperture's Focus on Cursor did, so it can sit in a
    /// corner while the pointer looks around the photo.
    Track,
}
impl Mode {
    /// In the order the menu lists them, with their names there.
    const ALL: [(Mode, &'static str); 3] = [
        (Mode::Follow, "Follow Pointer"),
        (Mode::Parked, "Stay in Place"),
        (Mode::Track, "Stay in Place, Track Pointer"),
    ];
}

/// Whether the magnifier is shown, and at what level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Magnifier {
    pub(in crate::app) on: bool,
    /// Index into [`LEVELS`]: the level chosen, which the lens shows where it
    /// magnifies the view enough, at the zoom it was chosen at, or while
    /// `raise` is off.
    level: usize,
    /// The view's zoom, in screen pixels per image pixel, the level was last
    /// chosen at by the wheel or the menu: there it is shown as chosen.
    chosen_at: Option<f32>,
    /// Adapt to Zoom Changes: whether, at another zoom than the level was
    /// chosen at, the lens shows a higher level than the one chosen where that
    /// one wouldn't magnify the view [`LEAST_MAGNIFICATION`] times. On by
    /// default; off, the lens can show the photo smaller than the view does,
    /// as Aperture's could.
    raise: bool,
    /// Where the lens sits, and what it shows: beside the pointer, or parked
    /// where it was put. Follow Pointer by default.
    mode: Mode,
    /// Where on the photo the loupe parked with Track Pointer last saw the
    /// pointer, as a fraction of the photo's width and height: it keeps
    /// showing that point while the pointer is off the photo, and as the
    /// photo pans. None until the pointer has been over the photo, when it
    /// shows the photo's middle.
    track: Option<[f32; 2]>,
    /// The parked loupe's glass's centre, as a fraction of the view's width
    /// and height: it stays where it was put as the photo pans and zooms under
    /// it, so it is never lost off screen, and keeps its place as the window
    /// is resized. In a bottom corner of the view until it is first moved;
    /// see [`home`].
    at: Option<[f32; 2]>,
    /// The glass's diameter in points, as the parked loupe's grip last left
    /// it, in either mode.
    diameter: f32,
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
            chosen_at: None,
            raise: true,
            mode: Mode::Follow,
            track: None,
            at: None,
            diameter: DIAMETER,
            wheel: 0.,
            fresh: false,
        }
    }
}
impl Magnifier {
    #[cfg(test)]
    pub(in crate::app) fn set_raise(&mut self, raise: bool) {
        self.raise = raise;
    }
    #[cfg(test)]
    pub(in crate::app) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }
    /// Whether the lens follows the pointer, rather than being parked.
    pub(in crate::app) fn follows(&self) -> bool {
        self.mode == Mode::Follow
    }
    /// The level the lens shows over a view drawn at `view` screen pixels per
    /// image pixel.
    pub(in crate::app) fn level(&self, view: f32) -> f32 {
        LEVELS[self.shown(view)].0
    }
    /// Index into [`LEVELS`] of the level the lens shows at `view`: the one
    /// chosen, or while `raise` is on the least that magnifies the view enough.
    fn shown(&self, view: f32) -> usize {
        self.level.max(self.floor(view))
    }
    /// Index into [`LEVELS`] of the least level the lens shows at `view`:
    /// none at the zoom the level was chosen at, which it shows as chosen.
    fn floor(&self, view: f32) -> usize {
        // Within 1%: the toolbar and the lens measure the view's zoom apart.
        let chosen_here = self
            .chosen_at
            .is_some_and(|at| (at - view).abs() <= at.abs() * 0.01);
        if self.raise && !chosen_here {
            least(view)
        } else {
            0
        }
    }
    /// Chooses the level at `index` at the view's zoom `view`: it shows there,
    /// even below what Adapt to Zoom Changes would raise it to, until the zoom
    /// changes.
    fn choose(&mut self, index: usize, view: f32) {
        self.level = index;
        self.chosen_at = Some(view);
    }
    /// The wheel over the lens this frame steps the level it shows at `view`.
    pub(in crate::app) fn read_wheel(&mut self, ui: &egui::Ui, view: f32) {
        let lines: f32 = ui
            .input(crate::app::develop::tools::brush_scroll::Scroll::read)
            .iter()
            .map(|s| s.lines)
            .sum();
        if lines != 0. {
            self.scroll(lines, view);
        }
    }
    /// A wheel scroll of `lines` notches at `view`: a whole notch either way
    /// chooses the level next to the one shown.
    fn scroll(&mut self, lines: f32, view: f32) {
        self.wheel += lines;
        let shown = self.shown(view);
        if self.wheel >= 1. {
            self.choose((shown + 1).min(LEVELS.len() - 1), view);
            self.wheel = 0.;
        } else if self.wheel <= -1. {
            self.choose(shown.saturating_sub(1), view);
            self.wheel = 0.;
        }
    }
    /// The parked glass's radius in `view`: the diameter set, or less where
    /// the view is too small to hold the loupe. The lens that follows the
    /// pointer is drawn over everything, and keeps its size.
    fn parked_radius(&self, view: Rect) -> f32 {
        let room = view.width().min(view.height()) - 2. * BEZEL;
        self.diameter.min(room).max(2. * BEZEL) / 2.
    }
    /// Where the lens is this frame over the photo at `photo`, in the photo
    /// view's visible area `view`, drawn at `scale` screen pixels per image
    /// pixel: under the pointer at `hover` while it follows it, when that is
    /// over the photo, or else parked, clear of the `minimap`'s corner until
    /// it is first moved. The wheel over it steps its level.
    pub(in crate::app) fn place(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
    ) -> Option<Placed> {
        let id = egui::Id::new("magnifier-parked");
        self.place_as(ui, id, hover, photo, view, scale, minimap)
    }
    /// As [`Self::place`], for one of several photo views drawn at once, as
    /// Compare's two: the parked loupe in each takes the pointer under its
    /// own `id`. All of them share one place in their views, so moving one
    /// moves the others.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn place_as(
        &mut self,
        ui: &egui::Ui,
        id: egui::Id,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
    ) -> Option<Placed> {
        if self.follows() {
            return self.under_pointer(ui, hover, photo, view, scale, true);
        }
        Some(self.parked(ui, id, hover, photo, view, scale, minimap))
    }
    /// The lens beside the pointer at `hover`, showing what it is on, when
    /// that is over the photo at `photo` in its visible `view`, whatever the
    /// mode. Its glass sits above and to the right of the pointer, or where
    /// the window hasn't room there, on another side ([`side`]), and slides
    /// round the pointer to it. With `wheel`, the wheel over the photo steps
    /// its level.
    pub(in crate::app) fn under_pointer(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        wheel: bool,
    ) -> Option<Placed> {
        let aim = hover.filter(|p| photo.contains(*p) && view.contains(*p))?;
        if wheel {
            self.read_wheel(ui, scale);
        }
        let radius = self.diameter / 2.;
        let ctx = ui.ctx();
        let target = side(aim, radius, ctx.content_rect());
        // Unwound to the turn nearest where the glass is, so it goes the
        // short way round, never across the pointer.
        let id = egui::Id::new("magnifier-side");
        let target = match ctx.data(|d| d.get_temp::<f32>(id.with("at"))) {
            Some(at) => {
                target + std::f32::consts::TAU * ((at - target) / std::f32::consts::TAU).round()
            }
            None => target,
        };
        let angle = ctx.animate_value_with_time(id, target, SIDE_TIME);
        ctx.data_mut(|d| d.insert_temp(id.with("at"), angle));
        Some(Placed {
            centre: aim + beside(angle, radius),
            aim,
            radius,
            context: 1.,
            parked: None,
            badge_hot: false,
        })
    }
    /// The parked loupe, in `view`, its centre anywhere in it, over the photo
    /// or the backdrop around it, and the rest of it free to hang off the
    /// view's edges, so that it reaches the photo's edges at any zoom. It
    /// takes the pointer over its body, to move it, over its grip, to resize
    /// it, and over its level, to open the magnifier's menu, so a click, drag
    /// or wheel on it never reaches the photo under it; around it the photo
    /// view works as it does without it. The wheel over any of it steps its
    /// level. With Track Pointer it shows what the pointer at `hover` is on
    /// while that is over the photo at `photo` and not over the loupe, and
    /// otherwise the point it last showed.
    #[allow(clippy::too_many_arguments)]
    fn parked(
        &mut self,
        ui: &egui::Ui,
        id: egui::Id,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
    ) -> Placed {
        let mut radius = self.parked_radius(view);
        let at = self.at.map(|[x, y]| view.lerp_inside(Vec2::new(x, y)));
        let at = at.unwrap_or_else(|| home(view, radius, minimap));
        let mut centre = view.clamp(at);
        let parts = Parts::new(centre, radius);
        let sense = egui::Sense::click_and_drag();
        // Only what is in view takes the pointer.
        let interact = |r: Rect, id, sense| ui.interact(r.intersect(view), id, sense);
        let body = parts
            .body
            .iter()
            .enumerate()
            .map(|(i, r)| interact(*r, id.with(i), sense))
            .reduce(|a, b| a.union(b))
            .expect("the body has parts");
        // Over the body, so they take the pointer there first.
        let grip = interact(parts.grip, id.with("grip"), egui::Sense::drag());
        let badge = interact(parts.badge, id.with("level"), egui::Sense::click());
        let badge = crate::app::ui::widgets::named(badge, "Magnifier level");
        if body.dragged() {
            centre += body.drag_delta();
        }
        if grip.dragged() {
            // The grip follows the pointer, as a window's corner does: the
            // loupe grows from its top left.
            let d = grip.drag_delta();
            let room = view.width().min(view.height()) - 2. * BEZEL;
            let most = MOST_DIAMETER.min(room).max(LEAST_DIAMETER);
            let diameter = (2. * radius + (d.x + d.y) / 2.).clamp(LEAST_DIAMETER, most);
            centre += Vec2::splat(diameter / 2. - radius);
            radius = diameter / 2.;
            self.diameter = diameter;
        }
        if body.dragged() || grip.dragged() {
            centre = view.clamp(centre);
            let at = (centre - view.min) / view.size();
            self.at = Some([at.x, at.y]);
        }
        if body.hovered() || grip.hovered() || badge.hovered() {
            self.read_wheel(ui, scale);
        }
        egui::Popup::menu(&badge).show(|ui| {
            self.menu(ui, scale);
        });
        let cursor = if grip.hovered() || grip.dragged() {
            Some(egui::CursorIcon::ResizeNwSe)
        } else if body.dragged() {
            Some(egui::CursorIcon::Grabbing)
        } else if body.hovered() {
            Some(egui::CursorIcon::Grab)
        } else {
            None
        };
        if let Some(cursor) = cursor {
            ui.ctx().set_cursor_icon(cursor);
        }
        let tracks = self.mode == Mode::Track;
        // On the loupe, or moving it, the pointer is not looking at the photo.
        let on_loupe = [&body, &grip, &badge]
            .iter()
            .any(|r| r.hovered() || r.dragged());
        if tracks
            && !on_loupe
            && let Some(p) = hover.filter(|p| photo.contains(*p) && view.contains(*p))
        {
            let at = (p - photo.min) / photo.size();
            self.track = Some([at.x, at.y]);
            // As the lens beside the pointer does: the pointer marks the
            // very point the glass shows.
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let aim = if tracks {
            let [x, y] = self.track.unwrap_or([0.5, 0.5]);
            photo.lerp_inside(Vec2::new(x, y))
        } else {
            centre
        };
        // Held, the glass widens to show where it is going; tracking, it
        // shows the pointer's point wherever it goes.
        let held = ui.ctx().animate_bool_with_time(
            id.with("held"),
            body.dragged() && !tracks,
            CONTEXT_TIME,
        );
        Placed {
            centre,
            aim,
            radius,
            context: 1. + (CONTEXT - 1.) * held,
            parked: Some(view),
            badge_hot: badge.hovered(),
        }
    }
    /// The magnifier's menu, as the toolbar's level drop-down and the parked
    /// loupe's level open it, over a view drawn at `view` screen pixels per
    /// image pixel: its levels, Adapt to Zoom Changes and its modes ([`Mode`]).
    /// True when a level or a mode was chosen, which shows the magnifier.
    fn menu(&mut self, ui: &mut egui::Ui, view: f32) -> bool {
        use crate::app::ui::widgets::{menu_item, menu_separator, menu_width};
        menu_width(ui, 0.);
        ui.spacing_mut().item_spacing.y = 0.;
        let shown = self.shown(view);
        let raised = shown != self.level;
        let mut chosen = false;
        // The level chosen is checked; the one Adapt to Zoom Changes shows in
        // its place says so.
        for (i, (_, name)) in LEVELS.iter().enumerate() {
            let auto = if raised && i == shown { "Auto" } else { "" };
            if menu_item(ui, name, auto, true, i == self.level) {
                self.choose(i, view);
                chosen = true;
                ui.close();
            }
        }
        menu_separator(ui);
        // Stays open, so the levels above show what it changes.
        if menu_item(ui, "Adapt to Zoom Changes", "", true, self.raise) {
            self.raise = !self.raise;
        }
        menu_separator(ui);
        for (mode, name) in Mode::ALL {
            if menu_item(ui, name, "", true, self.mode == mode) {
                self.mode = mode;
                chosen = true;
                ui.close();
            }
        }
        chosen
    }
}

/// Where a parked loupe whose glass has `radius` sits in `view` until it is
/// first moved: in the bottom right corner, out of the way of the photo's
/// middle, or the bottom left when the minimap's corner is the bottom right,
/// as it is by default. By the minimap's corner rather than whether it is
/// shown, so the loupe doesn't change sides as the view zooms.
fn home(view: Rect, radius: f32, minimap: Corner) -> Pos2 {
    let inset = radius + BEZEL + HOME_MARGIN;
    let y = view.bottom() - inset;
    if minimap == Corner::BottomRight {
        Pos2::new(view.left() + inset, y)
    } else {
        Pos2::new(view.right() - inset, y)
    }
}

/// How far the glass beside the pointer keeps clear of it, in points, past
/// the square a crosshair pointer reaches across, [`POINTER`] each way.
const CLEARANCE: f32 = crate::app::ui::design::space::M;
const POINTER: f32 = 10.;
/// Seconds the glass beside the pointer takes to slide round it to another
/// side.
const SIDE_TIME: f32 = 0.15;

/// Where the glass of `radius` sits from the pointer, as an angle from it:
/// above and to its right, unless the glass would be cut off by the edge of
/// `bounds`, the window: then to its left, or below it, or both.
fn side(pointer: Pos2, radius: f32, bounds: Rect) -> f32 {
    use std::f32::consts::FRAC_PI_4;
    let outer = radius + BEZEL;
    // Above first: the glass then looks ahead of the hand moving up the photo.
    [-FRAC_PI_4, -3. * FRAC_PI_4, FRAC_PI_4, 3. * FRAC_PI_4]
        .into_iter()
        .find(|angle| {
            let centre = pointer + beside(*angle, radius);
            bounds.contains_rect(Rect::from_center_size(centre, Vec2::splat(2. * outer)))
        })
        .unwrap_or(-FRAC_PI_4)
}

/// Where the centre of the glass of `radius` sits from the pointer, towards
/// `angle`: just far enough that its round body, which has no heel off the
/// parked loupe, doesn't cover the pointer.
fn beside(angle: f32, radius: f32) -> Vec2 {
    let towards = Vec2::angled(angle);
    // How far the pointer reaches towards the glass.
    let pointer = POINTER * (towards.x.abs() + towards.y.abs());
    towards * (radius + BEZEL + pointer + CLEARANCE)
}

/// The convex polygon `points` cut down to the part inside `rect`
/// (Sutherland and Hodgman's clipping, one edge of `rect` at a time).
fn clip_to(points: Vec<Pos2>, rect: Rect) -> Vec<Pos2> {
    let mut out = points;
    for edge in 0..4 {
        // How far inside this edge a point is.
        let inside = |p: Pos2| match edge {
            0 => p.x - rect.left(),
            1 => rect.right() - p.x,
            2 => p.y - rect.top(),
            _ => rect.bottom() - p.y,
        };
        let input = std::mem::take(&mut out);
        for (i, &p) in input.iter().enumerate() {
            let q = input[(i + 1) % input.len()];
            let (dp, dq) = (inside(p), inside(q));
            if dp >= 0. {
                out.push(p);
            }
            if (dp >= 0.) != (dq >= 0.) {
                out.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
    }
    out
}

/// The parked loupe's parts that take the pointer, for a glass of `radius` at
/// `centre`: its body, as two crossed bands and the heel, so that the photo
/// just past its rounded edge mostly stays the photo's; the resize grip in the
/// heel's corner, and the level beside it.
struct Parts {
    body: [Rect; 3],
    grip: Rect,
    badge: Rect,
}
impl Parts {
    fn new(centre: Pos2, radius: f32) -> Self {
        let outer = radius + BEZEL;
        let band = outer * 0.72;
        let corner = centre + Vec2::splat(outer);
        Self {
            body: [
                Rect::from_center_size(centre, Vec2::new(2. * outer, 2. * band)),
                Rect::from_center_size(centre, Vec2::new(2. * band, 2. * outer)),
                Rect::from_min_max(centre, corner),
            ],
            grip: Rect::from_min_max(corner - Vec2::splat(22.), corner),
            badge: Rect::from_min_max(corner - Vec2::new(66., 23.), corner - Vec2::new(24., 3.)),
        }
    }
}

/// Where the lens is this frame and how it is drawn; see [`Magnifier::place`].
pub(in crate::app) struct Placed {
    /// Where the glass is drawn.
    centre: Pos2,
    /// The point on screen the glass shows: the pointer, beside which the
    /// glass that follows it sits, or the parked loupe's centre, or with
    /// Track Pointer where the pointer last was on the photo.
    aim: Pos2,
    radius: f32,
    /// How many times wider than its level the glass shows the photo: 1 at
    /// rest, up to [`CONTEXT`] while the parked loupe is held.
    context: f32,
    /// The view a parked loupe is seen through, and clipped to.
    parked: Option<Rect>,
    /// The parked loupe's level is under the pointer, and lights up as a
    /// button does.
    badge_hot: bool,
}
impl Placed {
    /// The lens that follows the pointer over the photo at `from`, at the
    /// same point of another photo drawn at `to`, as Compare shows the
    /// candidate under the select's lens. None for a parked loupe, which each
    /// view places itself, and where that point is out of the other photo's
    /// visible `view`, as when it is zoomed in elsewhere.
    pub(in crate::app) fn mirrored(&self, from: Rect, to: Rect, view: Rect) -> Option<Placed> {
        if self.parked.is_some() {
            return None;
        }
        let at = (self.aim - from.min) / from.size();
        let aim = to.min + at * to.size();
        if !view.contains(aim) || !to.contains(aim) {
            return None;
        }
        Some(Placed {
            centre: aim + (self.centre - self.aim),
            aim,
            radius: self.radius,
            context: 1.,
            parked: None,
            badge_hot: false,
        })
    }
    /// The lens that follows the pointer with its glass, bezel and heel
    /// moved inside `bounds`, as the window, where even the side of the
    /// pointer [`side`] chose hasn't room: it still shows what the pointer
    /// is on. Unmoved when it is
    /// already inside, or when `bounds` is too small to hold it.
    pub(in crate::app) fn kept_in(self, bounds: Rect) -> Placed {
        let outer = self.radius + BEZEL;
        let room = bounds.shrink(outer);
        if !room.is_positive() {
            return self;
        }
        Placed {
            centre: room.clamp(self.centre),
            ..self
        }
    }
    /// The lens over a photo of `size` image pixels shown at `photo`, at
    /// `level`. The lens that follows the pointer is kept over the photo, and
    /// is None when the photo is smaller than it; the parked one shows what is
    /// under it, the backdrop past the photo's edges too.
    pub(in crate::app) fn lens(
        &self,
        photo: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
    ) -> Option<Lens<'_>> {
        let diameter = 2. * self.radius;
        let free = self.parked.is_some();
        let aim = Aim::new(self.aim, photo, size, level, ppp, diameter, free)?;
        let context = self.context.max(1.);
        let shown = Aim::new(self.aim, photo, size, level / context, ppp, diameter, free)?;
        Some(Lens {
            placed: self,
            aim,
            shown,
            context,
            level,
        })
    }
}

/// The lens over the photo: where it aims at its level, which is what is
/// rendered for it, and what its glass shows, wider while the parked loupe is
/// held.
pub(in crate::app) struct Lens<'a> {
    placed: &'a Placed,
    aim: Aim,
    shown: Aim,
    context: f32,
    level: f32,
}
impl Lens<'_> {
    /// The region to render or read for it; see `region_around`.
    pub(in crate::app) fn region(&self, size: [u32; 2]) -> [u32; 4] {
        self.aim.region(size)
    }
}

/// Index into [`LEVELS`] of the least level that enlarges a view drawn at `view`
/// screen pixels per image pixel [`LEAST_MAGNIFICATION`] times, or the top one.
fn least(view: f32) -> usize {
    let wanted = view * LEAST_MAGNIFICATION * (1. - 1e-3);
    LEVELS
        .iter()
        .position(|(level, _)| *level >= wanted)
        .unwrap_or(LEVELS.len() - 1)
}

/// Screen pixels per image pixel of a photo `size` image pixels wide drawn
/// `rect` points wide: the view's zoom, as the magnifier's levels count it.
pub(in crate::app) fn view_scale(rect: Rect, size: [u32; 2], ppp: f32) -> f32 {
    rect.width() * ppp / size[0].max(1) as f32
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
/// squared bottom-right heel when `parked`, which holds its controls, holding
/// the glass of `radius` at `centre`. Drawn under the glass.
fn paint_body(painter: &egui::Painter, centre: Pos2, radius: f32, parked: bool) {
    let outer = radius + BEZEL;
    // Off the parked loupe the heel shrinks into the body.
    let heel = if parked {
        Rect::from_min_max(centre, centre + Vec2::splat(outer))
    } else {
        Rect::from_center_size(centre, Vec2::ZERO)
    };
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
        if !parked {
            continue;
        }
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
    if parked {
        painter.rect_filled(heel, corner, BODY);
    }
}

/// The glass's rim and its depth, drawn over the glass; and with `controls`,
/// the parked loupe's, the level in the heel as the toolbar names it ("2×
/// ▾"), brighter while hot, and the resize grip in its corner.
fn paint_trim(painter: &egui::Painter, centre: Pos2, radius: f32, controls: Option<(f32, bool)>) {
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
    // Only the parked loupe can be taken hold of, to resize it or open its
    // menu.
    let Some((level, hot)) = controls else {
        return;
    };
    let corner = centre + Vec2::splat(outer);
    let ink = Color32::from_gray(if hot { 235 } else { 185 });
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

/// Where the camera mark sits on a loupe whose glass of `radius` is at
/// `centre`: when `parked`, in the heel above the grip, beside the level,
/// clear of the glass at every size the grip allows; on the lens beside the
/// pointer, which has no heel, on a badge at the bottom of its rim, where
/// it never faces the pointer, which is always off a diagonal.
fn camera_mark(centre: Pos2, radius: f32, parked: bool) -> Rect {
    if parked {
        let corner = centre + Vec2::splat(radius + BEZEL);
        Rect::from_center_size(corner - Vec2::new(13., 32.), Vec2::splat(13.))
    } else {
        Rect::from_center_size(
            centre + Vec2::new(0., radius + BEZEL / 2.),
            Vec2::splat(13.),
        )
    }
}
/// The radius of the badge the camera mark sits on, on the lens beside the
/// pointer.
const MARK_BADGE: f32 = 12.;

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
/// photo unless it is `free`, and how many image pixels a point inside it
/// spans (`k`).
struct Aim {
    centre: [f32; 2],
    k: f32,
    visible: f32,
}
impl Aim {
    /// None when kept in and the photo is smaller than a glass `diameter`
    /// points across at `level`.
    fn new(
        pos: Pos2,
        rect: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
        diameter: f32,
        free: bool,
    ) -> Option<Self> {
        let k = ppp / level;
        let visible = diameter * k;
        let half = visible / 2.;
        let under = [
            (pos.x - rect.left()) / rect.width() * size[0] as f32,
            (pos.y - rect.top()) / rect.height() * size[1] as f32,
        ];
        let centre = if free {
            under
        } else if visible >= size[0].min(size[1]) as f32 {
            return None;
        } else {
            [0, 1].map(|i| under[i].clamp(half, size[i] as f32 - half))
        };
        Some(Self { centre, k, visible })
    }
    fn region(&self, size: [u32; 2]) -> [u32; 4] {
        region_around(self.centre, self.visible, size)
    }
    /// Whether region `[x, y, w, h]`, in image pixels, covers all of the
    /// photo of `size` image pixels the lens shows.
    fn covered_by(&self, [x, y, w, h]: [f32; 4], size: [u32; 2]) -> bool {
        let half = self.visible / 2.;
        let low = [0, 1].map(|i| (self.centre[i] - half).max(0.));
        let high = [0, 1].map(|i| (self.centre[i] + half).min(size[i] as f32));
        // Off the photo, there is nothing of it to cover.
        if low[0] >= high[0] || low[1] >= high[1] {
            return true;
        }
        low[0] >= x && low[1] >= y && high[0] <= x + w && high[1] <= y + h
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

/// Draws the `lens`: the `sharp` region (its texture and `[x, y, w, h]` in
/// image pixels) when it covers what the glass shows, the whole `fitted`
/// preview of the photo of `size` image pixels meanwhile; then its bezel. While
/// the parked loupe is held, a circle on the wider view marks what it will
/// magnify. The lens that follows the pointer is drawn over everything, and
/// shows the pointer as a crosshair; the parked one sits in the view, under menus and other
/// windows.
pub(in crate::app) fn paint_lens(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<egui::TextureId>,
    size: [u32; 2],
) {
    let whole = [0., 0., size[0] as f32, size[1] as f32];
    paint_lens_with(ui, lens, sharp, fitted.map(|t| (t, whole)), size, None);
}

/// The camera's embedded preview standing in for the photo's 1:1 pixels in
/// the lens, which the mark in its heel says, and its hover tip.
pub(in crate::app) struct CameraMark {
    pub(in crate::app) id: egui::Id,
    pub(in crate::app) tip: String,
}
impl CameraMark {
    /// The mark for a camera preview `preview` pixels in size, of a photo
    /// `photo` pixels in size when that is known: one well short of the photo
    /// is named by its long edge, as its level is counted in its own pixels.
    pub(in crate::app) fn new(id: egui::Id, preview: [u32; 2], photo: Option<[u32; 2]>) -> Self {
        let long = |[w, h]: [u32; 2]| w.max(h);
        // A preview of the whole photo may still be a few rows or columns
        // short of its sensor's default crop.
        let reduced = photo.is_some_and(|photo| (long(preview) as f32) < 0.95 * long(photo) as f32);
        let tip = if reduced {
            format!("Camera preview, {} px, not your edit", long(preview))
        } else {
            "Camera preview, not your edit".to_owned()
        };
        Self { id, tip }
    }
}

/// [`paint_lens`], with the `fitted` preview's texture and the part of the
/// photo it shows, `[x, y, w, h]` in image pixels, as a cropped photo's is
/// of the camera's preview; and the camera `mark` in the heel while the
/// glass shows the camera's preview's pixels. Over the parked loupe, the
/// mark tells what it means when the pointer rests on it.
pub(in crate::app) fn paint_lens_with(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<(egui::TextureId, [f32; 4])>,
    size: [u32; 2],
    mark: Option<&CameraMark>,
) {
    let placed = lens.placed;
    let painter = if let Some(view) = placed.parked {
        ui.painter().with_clip_rect(ui.clip_rect().intersect(view))
    } else {
        ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("magnifier"),
        ))
    };
    let (pos, radius) = (placed.centre, placed.radius);
    let palette = crate::app::ui::theme::palette(ui.ctx());
    paint_body(&painter, pos, radius, placed.parked.is_some());
    painter.circle_filled(pos, radius, palette.photo_backdrop());
    let aim = &lens.shown;
    let sharp = sharp.filter(|(_, r)| aim.covered_by(*r, size));
    let mark = mark.filter(|_| sharp.is_some());
    let source = sharp.or(fitted);
    if let Some((texture, [x, y, w, h])) = source {
        let (centre, k) = (aim.centre, aim.k);
        let uv = |d: Vec2| Pos2::new((centre[0] + d.x * k - x) / w, (centre[1] + d.y * k - y) / h);
        // The glass, cut to the photo's edges, past which the backdrop shows.
        let photo = Rect::from_min_max(
            pos - Vec2::from(centre) / k,
            pos + (Vec2::new(size[0] as f32, size[1] as f32) - Vec2::from(centre)) / k,
        );
        const SEGMENTS: u32 = 96;
        let circle = (0..SEGMENTS)
            .map(|i| {
                pos + Vec2::angled(i as f32 / SEGMENTS as f32 * std::f32::consts::TAU) * radius
            })
            .collect();
        let shown = clip_to(circle, photo);
        if shown.len() >= 3 {
            let mut mesh = egui::Mesh::with_texture(texture);
            for (i, p) in shown.iter().enumerate() {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: *p,
                    uv: uv(*p - pos),
                    color: Color32::WHITE,
                });
                if i >= 2 {
                    mesh.add_triangle(0, i as u32 - 1, i as u32);
                }
            }
            painter.add(mesh);
        }
    }
    // Fades in as the glass widens, on what the glass will show.
    let held = (lens.context - 1.) / (CONTEXT - 1.);
    if held > 0.01 {
        let target = pos + Vec2::from(lens.aim.centre) / aim.k - Vec2::from(aim.centre) / aim.k;
        let r = radius / lens.context;
        let alpha = (held * 255.) as u8;
        painter.circle_stroke(
            target,
            r + 1.,
            Stroke::new(3., Color32::from_black_alpha(alpha / 2)),
        );
        painter.circle_stroke(
            target,
            r,
            Stroke::new(1.5, Color32::from_white_alpha(alpha)),
        );
    }
    let controls = placed.parked.map(|_| (lens.level, placed.badge_hot));
    paint_trim(&painter, pos, radius, controls);
    if let Some(mark) = mark {
        let at = camera_mark(pos, radius, placed.parked.is_some());
        if placed.parked.is_none() {
            painter.circle_filled(at.center(), MARK_BADGE, BODY);
        }
        crate::app::ui::icons::paint_at(
            &painter,
            crate::app::ui::icons::Icon::Camera,
            at.center(),
            at.height(),
            Color32::from_gray(185),
        );
        if let Some(view) = placed.parked {
            let response = ui.interact(at.intersect(view), mark.id, egui::Sense::hover());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &mark.tip)
            });
            response.on_hover_text(&mark.tip);
        }
    }
    // The glass sits beside the pointer, which marks the very point it
    // shows.
    if placed.parked.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        hide_cue(ui.ctx());
    }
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
        use crate::app::ui::widgets::{Joined, named, toolbar_segment};
        let chosen = self.view.magnifier.level;
        let level = self.view.magnifier.shown(self.magnifier_view());
        // Adapt to Zoom Changes shows a level above the one chosen, for this
        // zoom only.
        let raised = level != chosen;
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
                let label = ui.painter().text(
                    menu.rect.center() - Vec2::new(6., 0.),
                    egui::Align2::CENTER_CENTER,
                    LEVELS[level].1,
                    egui::FontId::proportional(text::LABEL),
                    color,
                );
                // A raised level is dotted underneath, as a value that is
                // not the one set.
                if raised && usable {
                    let y = label.bottom() + 1.5;
                    let mut x = label.left() + 1.;
                    while x <= label.right() {
                        ui.painter().circle_filled(Pos2::new(x, y), 0.75, color);
                        x += 3.;
                    }
                }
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
                let tip = if raised {
                    format!(
                        "Magnifier level: {} (raised from {} for this zoom by Adapt to Zoom Changes)",
                        LEVELS[level].1, LEVELS[chosen].1
                    )
                } else {
                    format!("Magnifier level: {}", LEVELS[level].1)
                };
                let menu = menu.on_hover_text(tip);
                let view = self.magnifier_view();
                egui::Popup::menu(&menu).show(|ui| {
                    if self.view.magnifier.menu(ui, view) && !self.view.magnifier.on {
                        self.toggle_magnifier();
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
    /// The view's zoom, in screen pixels per image pixel, as the toolbar names the
    /// magnifier's level by: Fit's until the photo's size is known.
    fn magnifier_view(&self) -> f32 {
        // Compare's sides zoom on their own: the active one's is named.
        if self.core.module == crate::app::Module::Library
            && let Some(library) = self.library_host_ref()
        {
            if library.compare_open() {
                return library.compare_magnifier_view().unwrap_or(0.);
            }
            // Survey's and the grid's photos: the one the lens was last over.
            if !library.loupe_open() {
                return library.hover_magnifier_view().unwrap_or(0.);
            }
        }
        if self.view.zoom.on {
            self.view.zoom.level
        } else {
            self.fit_level().unwrap_or(0.)
        }
    }
    /// The level the toolbar names: the one the lens shows at the view's zoom.
    #[cfg(test)]
    fn toolbar_magnifier_level(&self) -> f32 {
        self.view.magnifier.level(self.magnifier_view())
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
            // Survey's, the grid's and the filmstrip's photo goes too, even
            // where no view draws the lens to let it go.
            if let Some(mut library) = self.library_host() {
                library.release_hover_lens();
            }
        }
    }
    /// Once a frame, after the photo views: while the magnifier is on and
    /// follows the pointer, a small lens beside the pointer wherever the lens
    /// itself isn't drawn, in the views of photos it works in (Develop, the
    /// Library's Loupe, Compare and Survey, not the grid) and not over a dialog, so a key or button pressed away from the
    /// photo visibly does something. Not where the photo view keeps the
    /// pointer for something else (see [`hide_cue`]), nor while the loupe is
    /// parked, which shows itself.
    pub(in crate::app) fn magnifier_cue(&mut self, ctx: &egui::Context) {
        // Survey's lens follows the pointer whatever Follow Pointer says.
        let survey = self.core.module == crate::app::Module::Library
            && self.library_host_ref().is_some_and(|l| l.survey_open());
        let magnifier = &mut self.view.magnifier;
        if !magnifier.on || !(magnifier.follows() || survey) {
            return;
        }
        if std::mem::take(&mut magnifier.fresh) {
            ctx.request_repaint();
            return;
        }
        // Not in the grid, where most of the view isn't a photo.
        let in_view = match self.core.module {
            crate::app::Module::Develop => true,
            crate::app::Module::Library => self
                .library_host_ref()
                .is_some_and(|l| l.loupe_open() || l.compare_open() || l.survey_open()),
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
    /// beyond the view when zoomed in) in the visible `view`, when it is on and
    /// either parked or the pointer is over the photo, and asks for its region.
    pub(in crate::app) fn magnifier_ui(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        rect: Rect,
        view: Rect,
    ) {
        if self.view.magnifier.follows() && !hover.is_some_and(|p| rect.contains(p)) {
            return;
        }
        let Some(image) = self.core.document.full().cloned() else {
            return;
        };
        let recipe = self.effective_recipe();
        let g = Geometry::new(&image, &recipe, 0);
        let size = [g.width, g.height];
        let ppp = ui.ctx().pixels_per_point();
        let scale = view_scale(rect, size, ppp);
        let minimap = self.view.minimap.corner;
        let Some(placed) = self
            .view
            .magnifier
            .place(ui, hover, rect, view, scale, minimap)
        else {
            return;
        };
        let level = self.view.magnifier.level(scale);
        let Some(lens) = placed.lens(rect, size, level, ppp) else {
            return;
        };
        // As a 100% region of the edit is rendered.
        let max_edge = self.render_edges(&g).fit;
        self.schedule_magnifier(image, recipe, lens.region(size), max_edge);
        let magnifier = &self.preview.magnifier;
        let sharp = magnifier
            .texture
            .as_ref()
            .zip(magnifier.shown)
            .map(|(t, r)| (t.id(), r.map(|v| v as f32)));
        let fitted = self.preview.texture.as_ref().map(|t| t.id());
        paint_lens(ui, &lens, sharp, fitted, size);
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
        let job = MagnifierJob {
            image,
            recipe,
            measure_crop,
            ai,
            region,
            monitor: self.view.display_profile(),
            clipping: self.view.clipping.overlay(),
        };
        if self.preview.magnifier.submitted.as_ref() == Some(&job) {
            return;
        }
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
        });
    }
    /// A magnifier render arrived. Its texels are image pixels, each drawn
    /// across a whole number of screen pixels (the level), so it is sampled as
    /// hard pixels: even squares at any level, and no half-pixel blur at 1×.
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
                Picture::upload_with(
                    &mut self.preview.magnifier.texture,
                    ctx,
                    "magnifier",
                    image,
                    egui::TextureOptions::NEAREST,
                );
            }
            crate::app::worker::PreviewSurface::GpuLease { sdr, .. } => {
                if let Some(sdr) = self
                    .presentation
                    .present_lease_filtered(sdr, egui::TextureFilter::Nearest)
                {
                    self.preview.magnifier.texture = Some(Picture::presented_lease(sdr, None));
                }
            }
            crate::app::worker::PreviewSurface::ReadbackRgba8 {
                width,
                height,
                rgba,
            } => {
                let size = [width as usize, height as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Picture::upload_with(
                    &mut self.preview.magnifier.texture,
                    ctx,
                    "magnifier",
                    image,
                    egui::TextureOptions::NEAREST,
                );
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
        // 200 points across at 100%, with its margin, around the middle snapped to
        // steps of 50 pixels.
        assert_eq!(asked.region, [240, 240, 320, 320]);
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

    /// The lens shows its rendered region's pixels as hard squares, as the
    /// Library's lens does, while the fitted preview it stands in from stays
    /// smooth.
    #[test]
    fn the_lens_shows_hard_pixels() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        let (task, _) = editor.preview.magnifier.task.start();
        editor.magnifier_rendered(
            &ctx,
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[1.; 3]],
                },
                display_rgb: vec![255; 3],
                navigator: None,
            },
            crate::app::worker::RenderStage::Fit,
            task,
        );
        let options = |id| ctx.tex_manager().read().meta(id).map(|m| m.options);
        let lens = editor.preview.magnifier.texture.as_ref().unwrap().id();
        assert_eq!(options(lens), Some(egui::TextureOptions::NEAREST));
        let fitted = editor.preview.texture.as_ref().unwrap().id();
        assert_eq!(options(fitted), Some(egui::TextureOptions::LINEAR));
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

    /// The lens at 8× over a rendered region: a smooth gradient, a one-pixel
    /// checker and a thin diagonal, each image pixel an even, hard-edged square.
    #[test]
    fn shots_magnifier_lens_8x() {
        const SIDE: u32 = 120;
        let photo = Rect::from_min_size(Pos2::new(20., 20.), Vec2::splat(280.));
        crate::app::ui::shots::shot(
            "magnifier_lens_8x",
            Vec2::new(320., 320.),
            |e, ctx| {
                let rgb: Vec<u8> = (0..SIDE * SIDE)
                    .flat_map(|i| {
                        let (x, y) = (i % SIDE, i / SIDE);
                        let base = [60 + x, 90 + y / 2, 200 - x / 2].map(|v| v as u8);
                        if x.abs_diff(y) <= 1 {
                            [30, 30, 30]
                        } else if x > 64 && y < 56 && (x + y) % 2 == 0 {
                            [240, 240, 240]
                        } else {
                            base
                        }
                    })
                    .collect();
                let (task, _) = e.preview.magnifier.task.start();
                e.preview.magnifier.pending = Some([0, 0, SIDE, SIDE]);
                e.magnifier_rendered(
                    ctx,
                    crate::app::worker::PreviewSurface::CpuRgb8 {
                        image: crate::rendered::Rendered {
                            width: SIDE,
                            height: SIDE,
                            pixels: vec![[0.; 3]; (SIDE * SIDE) as usize],
                        },
                        display_rgb: rgb,
                        navigator: None,
                    },
                    crate::app::worker::RenderStage::Fit,
                    task,
                );
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 320., |ui| {
                    ui.set_height(320.);
                    let size = [SIDE, SIDE];
                    let pos = photo.center();
                    let placed = Placed {
                        centre: pos,
                        aim: pos,
                        radius: DIAMETER / 2.,
                        context: 1.,
                        parked: None,
                        badge_hot: false,
                    };
                    let lens = placed
                        .lens(photo, size, 8., ui.ctx().pixels_per_point())
                        .expect("the photo is wider than the lens");
                    let sharp = e
                        .preview
                        .magnifier
                        .texture
                        .as_ref()
                        .map(|t| (t.id(), [0., 0., SIDE as f32, SIDE as f32]));
                    paint_lens(ui, &lens, sharp, None, size);
                });
            },
        );
    }

    /// A parked loupe stays where it is put in the view: the wheel over it
    /// steps its level and leaves the photo where it is; off it the wheel pans
    /// the zoomed photo under it as it does with no loupe. A
    /// drag on its body moves it, not the photo; a drag on its grip resizes it
    /// from its top left.
    #[test]
    fn a_parked_loupe_stays_put_in_the_view() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.view.magnifier.mode = super::Mode::Parked;
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        let at = |p: Pos2| egui::Event::PointerMoved(p);
        let wheel = |delta: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., delta),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let button = |p: Pos2, pressed: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Parked in the view's bottom left until moved, clear of the minimap
        // in the bottom right; 200 points across.
        let inset = 100. + BEZEL + HOME_MARGIN;
        let middle = Pos2::new(inset, 600. - inset);
        frame(&mut editor, vec![at(middle)]);
        frame(&mut editor, vec![at(middle)]);
        let pan = editor.view.zoom.pan;
        assert_eq!(editor.toolbar_magnifier_level(), 2.);

        // The wheel over the loupe steps its level.
        frame(&mut editor, vec![at(middle), wheel(1.)]);
        frame(&mut editor, vec![at(middle)]);
        frame(&mut editor, vec![at(middle)]);
        assert_eq!(editor.toolbar_magnifier_level(), 4.);
        assert_eq!(editor.view.zoom.pan, pan);

        // A drag on its body moves it, and leaves the photo be.
        let from = middle - Vec2::new(0., 50.);
        let to = from + Vec2::new(50., -50.);
        frame(&mut editor, vec![at(from)]);
        frame(&mut editor, vec![button(from, true)]);
        frame(&mut editor, vec![at(to)]);
        frame(&mut editor, vec![at(to), button(to, false)]);
        assert_eq!(editor.view.zoom.pan, pan);
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.));
        let centre = |editor: &Editor| {
            let [x, y] = editor.view.magnifier.at.expect("moved");
            view.lerp_inside(Vec2::new(x, y))
        };
        let moved = centre(&editor);
        assert!(
            (moved - (middle + Vec2::new(50., -50.))).length() < 0.5,
            "{moved:?}"
        );

        // Its grip resizes it, the top left staying put.
        let grip = moved + Vec2::splat(100. + BEZEL - 8.);
        frame(&mut editor, vec![at(grip)]);
        frame(&mut editor, vec![button(grip, true)]);
        frame(&mut editor, vec![at(grip + Vec2::splat(40.))]);
        frame(
            &mut editor,
            vec![
                at(grip + Vec2::splat(40.)),
                button(grip + Vec2::splat(40.), false),
            ],
        );
        assert_eq!(editor.view.magnifier.diameter, 240.);
        assert!((centre(&editor) - (moved + Vec2::splat(20.))).length() < 0.5);
        let at_before = editor.view.magnifier.at;

        // Off the loupe, the wheel pans the photo under it; the loupe stays.
        let away = Pos2::new(300., 40.);
        frame(&mut editor, vec![at(away), wheel(-1.)]);
        frame(&mut editor, vec![at(away)]);
        frame(&mut editor, vec![at(away)]);
        assert_ne!(editor.view.zoom.pan, pan);
        assert_eq!(editor.view.magnifier.at, at_before);
        assert_eq!(editor.toolbar_magnifier_level(), 4.);

        // Dragged down past the view's edge, its centre reaches the edge, so
        // the photo's last rows can be magnified; the rest of it hangs off.
        let from = centre(&editor) - Vec2::new(0., 60.);
        let to = from + Vec2::new(0., 400.);
        frame(&mut editor, vec![at(from)]);
        frame(&mut editor, vec![button(from, true)]);
        frame(&mut editor, vec![at(to)]);
        frame(&mut editor, vec![at(to), button(to, false)]);
        assert_eq!(centre(&editor).y, 600.);
    }

    /// A circle cut to a rectangle keeps what is inside it, and the edge it
    /// is cut along; one wholly inside is kept whole, and one outside goes.
    #[test]
    fn the_glass_is_cut_to_the_photo() {
        let square = vec![
            Pos2::new(-1., -1.),
            Pos2::new(1., -1.),
            Pos2::new(1., 1.),
            Pos2::new(-1., 1.),
        ];
        let bottom = Rect::from_min_max(Pos2::new(-5., 0.), Pos2::new(5., 5.));
        let cut = clip_to(square.clone(), bottom);
        assert!(cut.iter().all(|p| p.y >= 0. && p.y <= 1.));
        assert_eq!(cut.len(), 4);
        assert!(cut.contains(&Pos2::new(1., 0.)) && cut.contains(&Pos2::new(-1., 0.)));
        let around = Rect::from_min_max(egui::pos2(-5., -5.), egui::pos2(5., 5.));
        assert_eq!(clip_to(square.clone(), around), square);
        let away = Rect::from_min_max(egui::pos2(3., 3.), egui::pos2(5., 5.));
        assert!(clip_to(square, away).is_empty());
    }

    /// A parked lens over the photo's bottom edge aims at the edge itself and
    /// needs a region only of the photo; the following lens is kept in.
    #[test]
    fn a_parked_lens_aims_at_what_is_under_it() {
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let size = [600, 400];
        let edge = Pos2::new(300., 400.);
        let parked = Aim::new(edge, photo, size, 1., 1., 200., true).unwrap();
        assert_eq!(parked.centre, [300., 400.]);
        let kept = Aim::new(edge, photo, size, 1., 1., 200., false).unwrap();
        assert_eq!(kept.centre, [300., 300.]);
        // Covered by a region reaching only the photo's edge.
        assert!(parked.covered_by([200., 300., 200., 100.], size));
        assert!(!parked.covered_by([200., 300., 200., 90.], size));
        // Wholly off the photo, there is nothing to cover.
        let off = Aim::new(Pos2::new(300., 700.), photo, size, 1., 1., 200., true).unwrap();
        assert!(off.covered_by([0., 0., 1., 1.], size));
    }

    /// A lens kept in the window moves its glass, bezel and heel inside it,
    /// and still shows what is under the pointer.
    #[test]
    fn a_lens_kept_in_the_window_still_shows_what_is_under_the_pointer() {
        let photo = Rect::from_min_size(Pos2::new(100., 680.), Vec2::new(150., 80.));
        let size = [1500, 800];
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 760.));
        let pointer = Pos2::new(130., 750.);
        let placed = Placed {
            centre: pointer,
            aim: pointer,
            radius: 100.,
            context: 1.,
            parked: None,
            badge_hot: false,
        };
        let region = placed.lens(photo, size, 1., 1.).unwrap().region(size);
        let kept = placed.kept_in(window);
        let outer = kept.radius + BEZEL;
        assert!(window.contains_rect(Rect::from_center_size(kept.centre, Vec2::splat(2. * outer))));
        assert_eq!(kept.lens(photo, size, 1., 1.).unwrap().region(size), region);
        // One already inside stays where it is.
        let inside = Placed {
            centre: Pos2::new(600., 380.),
            aim: Pos2::new(600., 380.),
            ..kept
        };
        assert_eq!(inside.kept_in(window).centre, Pos2::new(600., 380.));
    }

    /// The glass beside the pointer sits clear of it on every side, at every
    /// size the grip allows.
    #[test]
    fn the_glass_beside_the_pointer_never_covers_it() {
        use std::f32::consts::FRAC_PI_4;
        let pointer = Rect::from_center_size(Pos2::ZERO, Vec2::splat(2. * POINTER));
        for radius in [LEAST_DIAMETER / 2., DIAMETER / 2., MOST_DIAMETER / 2.] {
            let outer = radius + BEZEL;
            for angle in [-FRAC_PI_4, -3. * FRAC_PI_4, FRAC_PI_4, 3. * FRAC_PI_4] {
                let centre = Pos2::ZERO + beside(angle, radius);
                let nearest = pointer.clamp(centre);
                assert!(
                    (centre - nearest).length() >= outer + CLEARANCE - 0.01,
                    "the body covers the pointer at {angle}"
                );
            }
        }
    }

    /// The glass sits above and to the right of the pointer, and moves to
    /// its left near the window's right edge, below it near the top, and
    /// both in the top right corner.
    #[test]
    fn the_glass_beside_the_pointer_turns_from_the_window_edges() {
        use std::f32::consts::FRAC_PI_4;
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.));
        let radius = DIAMETER / 2.;
        assert_eq!(side(Pos2::new(600., 400.), radius, window), -FRAC_PI_4);
        assert_eq!(
            side(Pos2::new(1100., 400.), radius, window),
            -3. * FRAC_PI_4
        );
        assert_eq!(side(Pos2::new(600., 100.), radius, window), FRAC_PI_4);
        assert_eq!(side(Pos2::new(1100., 100.), radius, window), 3. * FRAC_PI_4);
        for p in [
            Pos2::new(600., 400.),
            Pos2::new(1100., 400.),
            Pos2::new(600., 100.),
            Pos2::new(1100., 100.),
        ] {
            let centre = p + beside(side(p, radius, window), radius);
            let body = Rect::from_center_size(centre, Vec2::splat(2. * (radius + BEZEL)));
            assert!(window.contains_rect(body), "cut off beside {p:?}");
        }
    }

    /// Following the pointer, the glass shows the point the pointer is on,
    /// from beside it, and shows the pointer as a crosshair.
    #[test]
    fn the_following_glass_shows_what_the_pointer_is_on_from_beside_it() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.toggle_magnifier();
        let pointer = Pos2::new(250., 350.);
        let mut cursor = egui::CursorIcon::Default;
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
            cursor = output.platform_output.cursor_icon;
        }
        assert_eq!(cursor, egui::CursorIcon::Crosshair);
        // The 800-pixel photo is centred in the 600-point view at 100%: the
        // pointer is on its pixel (350, 450).
        let [x, y, w, h] = editor.preview.magnifier.pending.expect("asked for");
        let middle = Pos2::new(x as f32 + w as f32 / 2., y as f32 + h as f32 / 2.);
        assert!(
            (middle - Pos2::new(350., 450.)).length() <= 13.,
            "{middle:?}"
        );
        let glass = Pos2::ZERO + pointer.to_vec2() + beside(-std::f32::consts::FRAC_PI_4, 100.);
        assert!(glass.x > pointer.x && glass.y < pointer.y);
    }

    /// Parked with Track Pointer, the loupe shows what the pointer is on
    /// while it is over the photo, and keeps showing that point while the
    /// pointer rests on the loupe or leaves the view.
    #[test]
    fn a_loupe_tracking_the_pointer_shows_what_it_was_last_on() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.view.magnifier.mode = super::Mode::Track;
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, event: egui::Event| {
            for _ in 0..2 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                        events: vec![event.clone()],
                        ..Default::default()
                    },
                    |ui| {
                        editor.viewport_ui(ui);
                    },
                )
                .textures_delta
                .clear();
            }
            let [x, y, w, h] = editor.preview.magnifier.pending.expect("asked for");
            Pos2::new(x as f32 + w as f32 / 2., y as f32 + h as f32 / 2.)
        };
        // The photo's pixel (550, 250) is under the point (450, 150).
        let shown = frame(
            &mut editor,
            egui::Event::PointerMoved(Pos2::new(450., 150.)),
        );
        assert!((shown - Pos2::new(550., 250.)).length() <= 13., "{shown:?}");
        // The loupe sits in the view's bottom left until moved.
        let inset = 100. + BEZEL + HOME_MARGIN;
        let on_loupe = Pos2::new(inset, 600. - inset);
        assert_eq!(
            frame(&mut editor, egui::Event::PointerMoved(on_loupe)),
            shown
        );
        assert_eq!(frame(&mut editor, egui::Event::PointerGone), shown);
        assert_eq!(editor.view.magnifier.at, None, "the loupe stays put");
        let moved = frame(
            &mut editor,
            egui::Event::PointerMoved(Pos2::new(300., 300.)),
        );
        assert!((moved - Pos2::new(400., 400.)).length() <= 13., "{moved:?}");
    }

    /// A photo for the parked loupe's shots: a gradient with a checker, rings
    /// and fine lines in it, 600 by 400 image pixels.
    fn parked_photo(ctx: &egui::Context) -> egui::TextureHandle {
        let (w, h) = (600usize, 400usize);
        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let ring = (((x - 420.).hypot(y - 150.) / 9.) as u32).is_multiple_of(2);
                if x > 80. && x < 240. && y > 220. && y < 340. {
                    let on = ((x / 4.) as u32 + (y / 4.) as u32).is_multiple_of(2);
                    return if on { [235; 3] } else { [40; 3] };
                }
                if (x - 420.).hypot(y - 150.) < 110. && ring {
                    return [250, 210, 90];
                }
                if (x as u32 + y as u32).is_multiple_of(23) {
                    return [20, 20, 30];
                }
                [
                    (60. + x / 5.) as u8,
                    (90. + y / 4.) as u8,
                    (190. - x / 6.) as u8,
                ]
            })
            .collect();
        ctx.load_texture(
            "parked-photo",
            egui::ColorImage::from_rgb([w, h], &rgb),
            egui::TextureOptions::LINEAR,
        )
    }

    /// Draws the photo at `photo` and the parked loupe on it, held by
    /// `context` when it is over 1.
    fn draw_parked(e: &mut Editor, ui: &egui::Ui, photo: Rect, context: f32) {
        let size = [600, 400];
        let texture = e.preview.texture.as_ref().expect("the photo").id();
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        ui.painter().image(texture, photo, uv, Color32::WHITE);
        let ppp = ui.ctx().pixels_per_point();
        let scale = view_scale(photo, size, ppp);
        let view = ui.max_rect();
        let mut placed = e
            .view
            .magnifier
            .place(ui, None, photo, view, scale, Corner::default())
            .expect("parked");
        if context > 1. {
            placed.context = context;
        }
        let level = e.view.magnifier.level(scale);
        let lens = placed.lens(photo, size, level, ppp).expect("fits");
        paint_lens(ui, &lens, None, Some(texture), size);
    }

    /// The parked loupe at rest on the photo, held, widened, with the circle
    /// on what it will magnify, and over the photo's bottom edge.
    #[test]
    fn shots_magnifier_parked() {
        for (name, context, at) in [
            ("magnifier_parked", 1., [0.62, 0.45]),
            ("magnifier_parked_held", CONTEXT, [0.8, 0.5]),
            // Over the photo's bottom edge, the backdrop past it.
            ("magnifier_parked_edge", 1., [0.4, 0.921]),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(560., 380.),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.mode = super::Mode::Parked;
                    e.view.magnifier.at = Some(at);
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        draw_parked(e, ui, photo, context);
                    });
                },
            );
        }
    }

    /// The pointer, as the system draws it over the lens that follows it, in
    /// the shots, which show no system pointer.
    fn paint_crosshair(ui: &egui::Ui, at: Pos2) {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Debug,
            egui::Id::new("shot-pointer"),
        ));
        for (width, color) in [(3., Color32::WHITE), (1., Color32::BLACK)] {
            let stroke = Stroke::new(width, color);
            painter.line_segment([at - Vec2::new(9., 0.), at + Vec2::new(9., 0.)], stroke);
            painter.line_segment([at - Vec2::new(0., 9.), at + Vec2::new(0., 9.)], stroke);
        }
    }

    /// The lens beside the pointer over the photo, above and to its right,
    /// below it near the window's top, and to its left near its right edge;
    /// and the loupe parked with Track Pointer, showing what the pointer is
    /// on across the photo.
    #[test]
    fn shots_magnifier_beside_the_pointer() {
        for (name, mode, pointer) in [
            (
                "magnifier_follow",
                super::Mode::Follow,
                Pos2::new(200., 260.),
            ),
            (
                "magnifier_follow_top",
                super::Mode::Follow,
                Pos2::new(200., 80.),
            ),
            (
                "magnifier_follow_right",
                super::Mode::Follow,
                Pos2::new(470., 250.),
            ),
            ("magnifier_track", super::Mode::Track, Pos2::new(420., 140.)),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(560., 380.),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.mode = mode;
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        let size = [600, 400];
                        let texture = e.preview.texture.as_ref().expect("the photo").id();
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                        ui.painter().image(texture, photo, uv, Color32::WHITE);
                        let ppp = ui.ctx().pixels_per_point();
                        let scale = view_scale(photo, size, ppp);
                        let view = ui.max_rect();
                        let magnifier = &mut e.view.magnifier;
                        let placed = magnifier
                            .place(ui, Some(pointer), photo, view, scale, Corner::default())
                            .expect("placed");
                        let level = magnifier.level(scale);
                        let lens = placed.lens(photo, size, level, ppp).expect("fits");
                        paint_lens(ui, &lens, None, Some(texture), size);
                        paint_crosshair(ui, pointer);
                    });
                },
            );
        }
    }

    /// The parked loupe's level, clicked, opens the magnifier's menu, with
    /// Stay in Place chosen.
    #[test]
    fn shots_magnifier_parked_menu() {
        crate::app::ui::shots::shot_clicking(
            "magnifier_parked_menu",
            Vec2::new(560., 520.),
            &["Magnifier level"],
            None,
            |e, ctx| {
                e.preview.texture = Some(parked_photo(ctx).into());
                e.view.magnifier.mode = super::Mode::Parked;
                e.view.magnifier.at = Some([0.35, 0.4]);
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 560., |ui| {
                    ui.set_height(520.);
                    let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                    draw_parked(e, ui, photo, 1.);
                });
            },
        );
    }

    /// The parked loupe over a RAW's camera preview, standing in while its
    /// 1:1 preview is built: the camera mark in its heel, its tip shown, of a
    /// preview of the whole photo and of a reduced one; at rest beside the
    /// level; and at the smallest size the grip allows, where the mark must
    /// still clear the glass.
    #[test]
    fn shots_magnifier_camera_preview() {
        for (name, photo_size, diameter, hover) in [
            ("magnifier_camera_preview", None, DIAMETER, true),
            (
                "magnifier_camera_preview_reduced",
                Some([2424, 1616]),
                DIAMETER,
                true,
            ),
            ("magnifier_camera_preview_at_rest", None, DIAMETER, false),
            (
                "magnifier_camera_preview_small",
                None,
                LEAST_DIAMETER,
                false,
            ),
        ] {
            let mark = CameraMark::new(egui::Id::new("shot-camera"), [600, 400], photo_size);
            let label = mark.tip.clone();
            crate::app::ui::shots::shot_clicking(
                name,
                Vec2::new(560., 380.),
                &[],
                hover.then_some(label.as_str()),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.mode = super::Mode::Parked;
                    e.view.magnifier.at = Some([0.55, 0.42]);
                    e.view.magnifier.diameter = diameter;
                },
                move |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        let size = [600, 400];
                        let texture = e.preview.texture.as_ref().expect("the photo").id();
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                        ui.painter().image(texture, photo, uv, Color32::WHITE);
                        let ppp = ui.ctx().pixels_per_point();
                        let scale = view_scale(photo, size, ppp);
                        let placed = e
                            .view
                            .magnifier
                            .place(ui, None, photo, ui.max_rect(), scale, Corner::default())
                            .expect("parked");
                        let level = e.view.magnifier.level(scale);
                        let lens = placed.lens(photo, size, level, ppp).expect("fits");
                        let whole = [0., 0., 600., 400.];
                        let mark = CameraMark {
                            id: mark.id,
                            tip: mark.tip.clone(),
                        };
                        paint_lens_with(
                            ui,
                            &lens,
                            Some((texture, whole)),
                            Some((texture, whole)),
                            size,
                            Some(&mark),
                        );
                    });
                },
            );
        }
    }

    /// The camera mark says the lens shows the camera's preview, and names
    /// one well short of the photo by its long edge, turned or not; a photo
    /// of unknown size is not said to be larger.
    #[test]
    fn the_camera_mark_names_a_reduced_preview_by_its_size() {
        let tip = |preview, photo| CameraMark::new(egui::Id::NULL, preview, photo).tip;
        let reduced = "Camera preview, 1616 px, not your edit";
        assert_eq!(tip([1616, 1080], Some([6000, 4000])), reduced);
        assert_eq!(tip([1080, 1616], Some([6000, 4000])), reduced);
        let whole = "Camera preview, not your edit";
        assert_eq!(tip([6000, 4000], Some([6000, 4000])), whole);
        // A few columns short of the sensor's default crop is the whole photo.
        assert_eq!(tip([5976, 3984], Some([6000, 4000])), whole);
        assert_eq!(tip([1616, 1080], None), whole);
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

    /// The lens magnifies the view at least twice: at Fit it shows the level
    /// chosen, near 100% 2× and at 150% 4×, and the level chosen is kept for
    /// when the view zooms out again.
    #[test]
    fn the_lens_magnifies_the_view_at_least_twice() {
        let magnifier = Magnifier::default();
        assert_eq!(magnifier.level(0.2), 1.);
        assert_eq!(magnifier.level(0.5), 1.);
        assert_eq!(magnifier.level(0.6), 2.);
        assert_eq!(magnifier.level(0.95), 2.);
        assert_eq!(magnifier.level(1.), 2.);
        assert_eq!(magnifier.level(1.5), 4.);
        assert_eq!(magnifier.level(2.5), 8.);
        assert_eq!(magnifier.level(4.), 8.);
        // Past what the top level can double, the top level.
        assert_eq!(magnifier.level(16.), 8.);
        let magnifier = Magnifier {
            level: 2,
            ..Default::default()
        };
        assert_eq!(magnifier.level(0.2), 4.);
        assert_eq!(magnifier.level(1.), 4.);
    }

    /// A wheel notch steps from the level the lens shows, a part notch waits for
    /// the rest of it, and down stops at the least level that magnifies the view
    /// twice.
    #[test]
    fn the_wheel_steps_from_the_level_shown() {
        let mut magnifier = Magnifier::default();
        magnifier.scroll(0.5, 0.2);
        assert_eq!(magnifier.level(0.2), 1.);
        magnifier.scroll(0.5, 0.2);
        assert_eq!(magnifier.level(0.2), 2.);
        magnifier.scroll(1., 0.2);
        magnifier.scroll(1., 0.2);
        magnifier.scroll(1., 0.2);
        assert_eq!(magnifier.level(0.2), 8.);
        magnifier.scroll(-1., 0.2);
        assert_eq!(magnifier.level(0.2), 4.);
        // Near 100% the lens shows 2× though 1× is chosen; up steps from 2×.
        let mut magnifier = Magnifier::default();
        assert_eq!(magnifier.level(0.95), 2.);
        magnifier.scroll(1., 0.95);
        assert_eq!(magnifier.level(0.95), 4.);
        magnifier.scroll(-1., 0.95);
        assert_eq!(magnifier.level(0.95), 2.);
    }

    /// Adapt to Zoom Changes yields to a level chosen: the wheel or the menu
    /// sets one below what it would raise the lens to, which shows at that
    /// zoom; a change of zoom raises it again.
    #[test]
    fn a_level_chosen_overrides_adapting_to_the_zoom() {
        let mut magnifier = Magnifier::default();
        magnifier.scroll(-1., 0.95);
        assert_eq!(magnifier.level(0.95), 1.);
        // Within a hair of that zoom, as the toolbar and the lens measure it.
        assert_eq!(magnifier.level(0.951), 1.);
        assert_eq!(magnifier.level(1.5), 4.);
        assert_eq!(magnifier.level(0.2), 1.);
        // Chosen from the menu, at 150%.
        magnifier.choose(1, 1.5);
        assert_eq!(magnifier.level(1.5), 2.);
        assert_eq!(magnifier.level(0.95), 2.);
        assert_eq!(magnifier.level(2.5), 8.);
    }

    /// With Adapt to Zoom Changes off, the lens shows the level chosen at any zoom, smaller
    /// than the view or not, and the wheel steps down to 1×.
    #[test]
    fn without_adapting_to_zoom_changes_the_lens_shows_the_level_chosen() {
        let mut magnifier = Magnifier {
            raise: false,
            ..Default::default()
        };
        assert_eq!(magnifier.level(1.5), 1.);
        magnifier.scroll(1., 1.5);
        assert_eq!(magnifier.level(1.5), 2.);
        magnifier.scroll(-1., 1.5);
        magnifier.scroll(-1., 1.5);
        assert_eq!(magnifier.level(1.5), 1.);
        // Turned back on, the 1× chosen at this zoom stays; another zoom
        // raises it.
        magnifier.raise = true;
        assert_eq!(magnifier.level(1.5), 1.);
        assert_eq!(magnifier.level(1.6), 4.);
    }

    /// Zoomed in, the wheel over the lens steps its level, from the least that
    /// magnifies the view twice down to 1× if asked, and doesn't pan the photo
    /// under it.
    #[test]
    fn zoomed_in_the_wheel_over_the_lens_sets_its_level() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, delta: f32| {
            let mut events = vec![egui::Event::PointerMoved(Pos2::new(100., 100.))];
            if delta != 0. {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(0., delta),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        frame(&mut editor, 0.);
        let pan = editor.view.zoom.pan;
        assert_eq!(editor.toolbar_magnifier_level(), 2.);
        let steps = [
            (1., 4.),
            (1., 8.),
            (1., 8.),
            (-1., 4.),
            (-1., 2.),
            (-1., 1.),
            (-1., 1.),
        ];
        for (delta, level) in steps {
            frame(&mut editor, delta);
            // The rest of a smooth scroll, which would pan.
            frame(&mut editor, 0.);
            frame(&mut editor, 0.);
            assert_eq!(editor.view.magnifier.level(1.), level);
            assert_eq!(editor.toolbar_magnifier_level(), level);
            assert_eq!(editor.view.zoom.pan, pan);
        }
        // Off, the wheel pans as before.
        editor.toggle_magnifier();
        frame(&mut editor, -1.);
        frame(&mut editor, 0.);
        assert_ne!(editor.view.zoom.pan, pan);
    }
}

#[cfg(test)]
#[path = "magnifier_editor_tests.rs"]
mod editor_tests;
