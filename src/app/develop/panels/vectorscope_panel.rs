//! The vectorscope's card under the histogram: the whole photo's chroma as a
//! monochrome trace, on a quiet graticule: a plain rim, a
//! short tick of each primary's and secondary's color on it keying its
//! direction, a mark at the neutral centre and the skin tone line. While the
//! pointer is over the photo, a ring marks where the pixel under it lands. It
//! has no color bar boxes: a photo is never a test signal, and sRGB output can't
//! break broadcast limits, so they would only be clutter. Its menu shows the
//! line, zooms to twice the scale or hides the scope; the button in its corner
//! zooms too, and dragging the card's bottom edge resizes it.
use crate::app::Editor;
use crate::app::develop::vectorscope::{DEFAULT_SIDE, MIN_SIDE};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{context_menu, menu_item, menu_separator, menu_width};
use crate::rendered::{CLIP_SECTORS, VECTORSCOPE_CELLS, Vectorscope, chroma};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The skin tone line's angle, in degrees counterclockwise from +Cb. It is the
/// NTSC I axis, which broadcast and grading scopes keep on Rec. 709 scopes: skin of
/// every complexion falls near it, differing in saturation more than in hue.
pub(in crate::app) const SKIN_TONE_DEGREES: f32 = 123.;
/// The zoom button in the scope's corner, by its id, so a test can find it.
pub(in crate::app) fn zoom_button_id() -> egui::Id {
    egui::Id::new("vectorscope-zoom")
}
/// The grip along the scope card's bottom edge that resizes the scope.
pub(in crate::app) fn resize_grip_id() -> egui::Id {
    egui::Id::new("vectorscope-resize")
}
/// How far the resize grip reaches above and below the card's bottom edge, in
/// points: inside its bottom padding, and a little past it, as a panel's edge
/// takes the pointer a little either side.
const GRIP_REACH: (f32, f32) = (space::M, space::XXS);
/// The primaries and secondaries clockwise from red's eleven o'clock, by their
/// encoded sRGB: red, magenta, blue, cyan, green and yellow.
const TARGETS: [[f32; 3]; 6] = [
    [1., 0., 0.],
    [1., 0., 1.],
    [0., 0., 1.],
    [0., 1., 1.],
    [0., 1., 0.],
    [1., 1., 0.],
];
/// The share of the photo's pixels clipping in one hue sector at which the rim
/// starts to light there, and the share at which it is fully lit.
const CLIP_SHOWN: (f32, f32) = (0.0005, 0.05);
/// How much of its hue a lit stretch of rim keeps, the rest a light gray.
const CLIP_SATURATION: f32 = 0.6;

/// How far the centre mark reaches each way, in points.
const CENTRE_MARK: f32 = 3.;
/// How far a target's color key reaches out from the rim, in points.
const KEY_LENGTH: f32 = 4.;
/// How much of a target's own color its key keeps, the rest a mid gray: enough
/// to name the direction, quiet beside the trace.
const KEY_SATURATION: f32 = 0.55;
/// The skin tone line's color: a warm, light tone that reads on the trace.
const SKIN_LINE: Color32 = Color32::from_rgba_premultiplied(150, 114, 90, 160);
/// The share of the scope's side Cb and Cr from -0.5 to 0.5 take, leaving a
/// margin for the targets at the edge.
const INSET: f32 = 0.94;

/// How many points one unit of Cb or Cr spans in `plot`, the square the scope
/// fills: Cb ±0.5 across nearly all of it ([`INSET`]), or ±0.25 `zoomed`.
fn scale(plot: Rect, zoomed: bool) -> f32 {
    plot.width() * INSET * if zoomed { 2. } else { 1. }
}

/// The trace of `scope` as an image the size of its grid, or of its middle half
/// `zoomed`: each cell's light by how many pixels it holds, on a logarithmic
/// scale up to its busiest cells', in `look`'s color. Premultiplied, so it adds
/// light over the well behind it.
pub(in crate::app) fn trace_image(
    scope: &Vectorscope,
    zoomed: bool,
    look: Look,
) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    if look == Look::Reference {
        return footprint_image(scope, from, size);
    }
    // Smoothed, as a density estimate: the cloud's shape, not each sample's
    // cell, which at this grid's size is mostly the sampling's own speckle.
    let smoothed = box_blur(&box_blur(scope.cells(), n), n);
    let cells = &smoothed[..];
    let full = busiest(cells);
    let ln_scale = (1. + TRACE_GAIN).ln();
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let d = cells[row * n + col];
            if d <= 0. || full <= 0. {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            let light = ((1. + TRACE_GAIN * d / full).ln() / ln_scale).min(1.);
            let [r, g, b] = [LIVE_GRAY; 3].map(|v| v * light);
            pixels.push(Color32::from_rgba_premultiplied(
                (r * 255. + 0.5) as u8,
                (g * 255. + 0.5) as u8,
                (b * 255. + 0.5) as u8,
                (light * 255. + 0.5) as u8,
            ));
        }
    }
    egui::ColorImage::new([size, size], pixels)
}
/// How a trace is drawn: the edit's as monochrome points, as most scopes draw
/// it, leaving color to mean something; the Reference View photo's as a solid
/// blue footprint under it ([`footprint_image`]), so the two read apart
/// wherever they lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Look {
    Live,
    Reference,
}
/// The live trace's gray.
const LIVE_GRAY: f32 = 0.9;
/// The reference's color: the histogram's blue, so it reads as solidly.
const REFERENCE_BLUE: [f32; 3] = [0.22, 0.41, 0.86];
/// How opaque the reference's footprint is inside, where it is solid.
const REFERENCE_OPACITY: f32 = 0.7;
/// Where the footprint's soft edge runs, in the trace's light (0–1) of the
/// blurred grid: clear below the first, solid from the second.
const FOOTPRINT_EDGE: (f32, f32) = (0.12, 0.3);

/// The reference's footprint: the area its colors cover, a solid fill of
/// [`REFERENCE_BLUE`] with a soft edge, not a trace of points, so the edit's
/// white points read over it as plainly as the histogram's solid channels. The
/// grid is blurred first, so the area follows the cloud, not each speck; the
/// image covers `size` cells from `from` across and down.
fn footprint_image(scope: &Vectorscope, from: usize, size: usize) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let blurred = box_blur(&box_blur(scope.cells(), n), n);
    let full = busiest(&blurred);
    let ln_scale = (1. + TRACE_GAIN).ln();
    let (lo, hi) = FOOTPRINT_EDGE;
    let [r, g, b] = REFERENCE_BLUE;
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let d = blurred[row * n + col];
            let light = if d > 0. && full > 0. {
                ((1. + TRACE_GAIN * d / full).ln() / ln_scale).min(1.)
            } else {
                0.
            };
            let t = ((light - lo) / (hi - lo)).clamp(0., 1.);
            let a = t * t * (3. - 2. * t) * REFERENCE_OPACITY;
            pixels.push(Color32::from_rgba_premultiplied(
                (r * a * 255. + 0.5) as u8,
                (g * a * 255. + 0.5) as u8,
                (b * a * 255. + 0.5) as u8,
                (a * 255. + 0.5) as u8,
            ));
        }
    }
    egui::ColorImage::new([size, size], pixels)
}
/// `cells`, an `n`-square grid, averaged over 3 × 3 cells.
fn box_blur(cells: &[f32], n: usize) -> Vec<f32> {
    let mut out = vec![0.; n * n];
    for row in 0..n {
        for col in 0..n {
            let mut sum = 0.;
            for r in row.saturating_sub(1)..=(row + 1).min(n - 1) {
                for c in col.saturating_sub(1)..=(col + 1).min(n - 1) {
                    sum += cells[r * n + c];
                }
            }
            out[row * n + col] = sum / 9.;
        }
    }
    out
}

/// How much the logarithmic scale lifts sparse cells: a cell with a
/// hundredth of the busiest cells' pixels shows at about a quarter of their
/// light, one with a thousandth at a twentieth.
const TRACE_GAIN: f32 = 400.;

/// The trace's full light: the share of pixels its busiest cells hold, the 99.5th
/// percentile of the cells holding any, so one flat color doesn't dim the rest.
fn busiest(cells: &[f32]) -> f32 {
    let mut held: Vec<f32> = cells.iter().copied().filter(|d| *d > 0.).collect();
    if held.is_empty() {
        return 0.;
    }
    let k = ((held.len() - 1) as f32 * 0.995) as usize;
    *held.select_nth_unstable_by(k, f32::total_cmp).1
}

/// The pure hue in the direction `angle` (radians counterclockwise from +Cb), as
/// encoded sRGB: Rec. 709's inverse of a chroma in that direction, stretched so
/// its channels span 0 to 1, so blue is `[0, 0, 1]` rather than a pastel.
fn vivid(angle: f32) -> [f32; 3] {
    let (cb, cr) = (0.1 * angle.cos(), 0.1 * angle.sin());
    let y = 0.5;
    let r = y + 1.5748 * cr;
    let b = y + 1.8556 * cb;
    let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
    let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
    [r, g, b].map(|v| (v - lo) / (hi - lo).max(1e-6))
}
/// `rgb` (encoded, 0–1) as a color `alpha` opaque.
fn color(rgb: [f32; 3], alpha: f32) -> Color32 {
    let [r, g, b] = rgb.map(|v| (v * 255. + 0.5) as u8);
    Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255. + 0.5) as u8)
}
/// How brightly the rim lights for a sector where `share` of the photo's pixels
/// clip, from 0 to 1 on a logarithmic scale ([`CLIP_SHOWN`]); `None` below it.
fn clip_light(share: f32) -> Option<f32> {
    let (from, full) = CLIP_SHOWN;
    (share >= from).then(|| ((share / from).ln() / (full / from).ln()).clamp(0., 1.))
}

impl Editor {
    /// The vectorscope: the trace of the shown edit's whole photo on its
    /// graticule, square, at the side the user chose, or as wide as the panel
    /// allows if it is narrower. A right-click opens its menu. Returns the side
    /// drawn and the widest it could be, for [`Self::vectorscope_resize_grip`].
    pub(in crate::app) fn vectorscope_ui(&mut self, ui: &mut egui::Ui) -> (f32, f32) {
        let palette = theme::palette(ui.ctx());
        let widest = ui.available_width();
        let side = f32::from(self.view.vectorscope.side).min(widest);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), side), Sense::hover());
        let plot = Rect::from_center_size(row.center(), Vec2::splat(side));
        let response = ui
            .interact(plot, ui.id().with("vectorscope"), Sense::click())
            .on_hover_text(
                "Vectorscope of the whole photo: hue around the circle, saturation out \
                 from the centre, in Rec. 709. Ticks of color on the rim key each \
                 direction; the rim lights where colors clip; the line marks skin tones, and \
                 a ring the pixel under the pointer. In Reference View, the reference \
                 photo's colors show as a blue area beneath.",
            );
        let view = self.view.vectorscope;
        let painter = ui.painter_at(plot);
        painter.rect_filled(plot, radius::SMALL, palette.tone(Tone::WELL));
        let centre = plot.center();
        let scale = scale(plot, view.zoomed);
        let point = |[cb, cr]: [f32; 2]| centre + Vec2::new(cb, -cr) * scale;
        // A plain rim at Cb and Cr of ±0.5, or ±0.25 zoomed, and a small mark at
        // the centre, where every neutral belongs; nothing else competes with the
        // trace.
        let rim = if view.zoomed { 0.25 } else { 0.5 } * scale;
        painter.circle_stroke(centre, rim, Stroke::new(1., palette.tone(Tone::OUTLINE)));
        let mark = Stroke::new(1., palette.tone(Tone::OUTLINE));
        for axis in [Vec2::X, Vec2::Y] {
            painter.line_segment(
                [centre - axis * CENTRE_MARK, centre + axis * CENTRE_MARK],
                mark,
            );
        }
        // Each primary's and secondary's direction keyed by a short tick of its
        // muted color just outside the rim, in place of a label.
        for rgb in TARGETS {
            let [cb, cr] = chroma(rgb);
            let ray = Vec2::new(cb, -cr).normalized();
            let muted = rgb.map(|v| 0.5 + (v - 0.5) * KEY_SATURATION);
            painter.line_segment(
                [
                    centre + ray * (rim + 1.),
                    centre + ray * (rim + 1. + KEY_LENGTH),
                ],
                Stroke::new(2., color(muted, 1.)),
            );
        }

        let due = self.vectorscope_due();
        let ctx = ui.ctx().clone();
        let trace = self.vectorscope.trace(due, view.zoomed, |scope| {
            let image = trace_image(scope, view.zoomed, Look::Live);
            ctx.load_texture("vectorscope", image, egui::TextureOptions::LINEAR)
        });
        // In Reference View, the reference photo's trace as a ghost under it.
        let reference = self.reference_scope_due();
        let ghost = self.reference_scope.trace(reference, view.zoomed, |scope| {
            let image = trace_image(scope, view.zoomed, Look::Reference);
            ctx.load_texture("vectorscope-reference", image, egui::TextureOptions::LINEAR)
        });
        let clipped = trace
            .is_some()
            .then(|| self.vectorscope.clipped())
            .flatten();
        // Each image spans Cb ±0.5, or its middle half zoomed: the same size.
        let shown = Rect::from_center_size(centre, Vec2::splat(plot.width() * INSET));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        // The reference under the edit's trace.
        for texture in [&ghost, &trace].into_iter().flatten() {
            painter.image(texture.id(), shown, uv, Color32::WHITE);
        }

        // The rim lights in the hues whose colors clip, by how much of the photo
        // does: a gauge, dark while nothing clips.
        for (sector, share) in clipped.into_iter().flatten().enumerate() {
            let Some(light) = clip_light(share) else {
                continue;
            };
            let width = std::f32::consts::TAU / CLIP_SECTORS as f32;
            let from = sector as f32 * width;
            let arc: Vec<Pos2> = (0..=4)
                .map(|k| {
                    let a = from + width * k as f32 / 4.;
                    centre + Vec2::new(a.cos(), -a.sin()) * rim
                })
                .collect();
            let hue = vivid(from + width / 2.).map(|v| 0.6 + (v - 0.6) * CLIP_SATURATION);
            painter.add(egui::Shape::line(
                arc,
                Stroke::new(1.5, color(hue, 0.2 + 0.5 * light)),
            ));
        }
        if view.skin_line {
            let angle = SKIN_TONE_DEGREES.to_radians();
            let end = centre + Vec2::new(angle.cos(), -angle.sin()) * rim;
            painter.line_segment([centre, end], Stroke::new(1., SKIN_LINE));
        }
        // Where the pixel under the pointer lands: a ring a dark edge keeps
        // readable on any trace.
        if let Some(rgb) = self.view.readout.shown {
            let at = point(chroma(rgb));
            painter.circle_stroke(at, 3., Stroke::new(2., Color32::from_black_alpha(90)));
            painter.circle_stroke(
                at,
                3.,
                Stroke::new(1., palette.tone(Tone::BRIGHT).gamma_multiply(0.85)),
            );
        }
        // Drawn after the scope's own area, so its clicks stay the button's.
        self.vectorscope_zoom_button(ui, row);

        context_menu(&response, |ui| {
            menu_width(ui, 200.);
            ui.spacing_mut().item_spacing.y = 0.;
            let view = &mut self.view.vectorscope;
            if menu_item(ui, "Skin Tone Line", "", true, view.skin_line) {
                view.skin_line = !view.skin_line;
                ui.close();
            }
            if menu_item(ui, "Zoom 2×", "", true, view.zoomed) {
                view.zoomed = !view.zoomed;
                ui.close();
            }
            menu_separator(ui);
            if menu_item(ui, "Hide Vectorscope", "", true, false) {
                view.shown = false;
                ui.close();
            }
        });
        if response.double_clicked() {
            self.view.vectorscope.zoomed = !self.view.vectorscope.zoomed;
        }
        (side, widest)
    }

    /// The zoom button: "2×" in the top left of the scope's `row`, the one
    /// corner no key reaches, lit while zoomed, as a toolbar's toggles are.
    fn vectorscope_zoom_button(&mut self, ui: &mut egui::Ui, row: Rect) {
        let palette = theme::palette(ui.ctx());
        let zoomed = self.view.vectorscope.zoomed;
        let galley = ui.painter().layout_no_wrap(
            "2×".into(),
            egui::FontId::proportional(text::SMALL),
            Color32::PLACEHOLDER,
        );
        let size = galley.size() + Vec2::new(2. * space::XS, space::XXS);
        let rect = Rect::from_min_size(row.left_top(), size);
        let response = ui.interact(rect, zoom_button_id(), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                zoomed,
                "Zoom 2×",
            )
        });
        let hovered = response.hovered() && ui.is_enabled();
        let fill = palette.tone(if zoomed {
            Tone::HOVER
        } else if hovered {
            Tone::OUTLINE
        } else {
            Tone::CARD
        });
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
        let ink = palette.tone(if !ui.is_enabled() {
            Tone::DISABLED
        } else if zoomed || hovered {
            Tone::STRONG
        } else {
            Tone::MUTED
        });
        ui.painter()
            .galley(rect.center() - galley.size() / 2., galley, ink);
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if zoomed {
                "Back to the full scale"
            } else {
                "Zoom 2×: twice the scale, for the low saturations most photos have"
            });
        if response.clicked() {
            self.view.vectorscope.zoomed = !zoomed;
        }
    }

    /// The grip along the bottom edge of `card`, the scope's card: dragging it
    /// makes the scope taller or shorter, from [`MIN_SIDE`] to `widest`, and a
    /// double-click puts it back to [`DEFAULT_SIDE`]. Like the panel's own edge,
    /// it shows only under the pointer. `side` is the side drawn this frame.
    pub(in crate::app) fn vectorscope_resize_grip(
        &mut self,
        ui: &mut egui::Ui,
        card: Rect,
        side: f32,
        widest: f32,
    ) {
        let (above, below) = GRIP_REACH;
        let rect = Rect::from_x_y_ranges(
            card.x_range(),
            card.bottom() - above..=card.bottom() + below,
        );
        let id = resize_grip_id();
        let response = ui
            .interact(rect, id, Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeVertical);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), "Vectorscope size")
        });
        // From the side drawn when the drag began, by how far the pointer has
        // moved since, so no whole-point rounding of each frame's step adds up.
        let start = id.with("start");
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(start, side));
        }
        if response.dragged()
            && let Some(from) = ui.data(|d| d.get_temp::<f32>(start))
            && let (Some(origin), Some(at)) =
                ui.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos()))
        {
            let most = widest.max(f32::from(MIN_SIDE));
            let to = (from + at.y - origin.y).clamp(f32::from(MIN_SIDE), most);
            self.view.vectorscope.side = to.round() as u16;
        }
        if response.double_clicked() {
            self.view.vectorscope.side = DEFAULT_SIDE;
        }
        if response.hovered() || response.dragged() {
            let palette = theme::palette(ui.ctx());
            let tone = if response.dragged() {
                Tone::SOFT
            } else {
                Tone::OUTLINE_STRONG
            };
            let grip = Rect::from_center_size(
                egui::pos2(card.center().x, card.bottom() - space::XS),
                Vec2::new(space::XXXL, space::XXS),
            );
            ui.painter()
                .rect_filled(grip, radius::SMALL, palette.tone(tone));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rim and the trace share a scale: the trace image spans Cb ±0.5, the
    /// rim's reach, and zoomed its middle half spans the same width, at twice
    /// the scale. The keys and the trace agree on each direction's color, and
    /// the skin tone line runs between red and yellow, nearer red.
    #[test]
    fn the_graticule_agrees_with_the_trace() {
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let shown = plot.width() * INSET;
        assert!((0.5 * scale(plot, false) - shown / 2.).abs() < 1e-4);
        assert!((0.25 * scale(plot, true) - shown / 2.).abs() < 1e-4);
        // The trace's hue in a target's direction is that target's color.
        for rgb in TARGETS {
            let [cb, cr] = chroma(rgb);
            let hue = vivid(cr.atan2(cb));
            for c in 0..3 {
                assert_eq!(hue[c] > 0.5, rgb[c] > 0.5, "{rgb:?}: {hue:?}");
            }
        }
        let red = chroma([1., 0., 0.]);
        let degrees = red[1].atan2(red[0]).to_degrees();
        let yellow = chroma([1., 1., 0.]);
        let yellow = yellow[1].atan2(yellow[0]).to_degrees();
        assert!(degrees < SKIN_TONE_DEGREES && SKIN_TONE_DEGREES < yellow);
    }

    /// The edit's trace is a neutral, smoothed cloud; the reference is a solid
    /// blue area over where its colors lie, covering the cloud, and clear far
    /// from it.
    #[test]
    fn the_reference_is_a_solid_blue_footprint() {
        let scope = Vectorscope::of(&[[0.9, 0.2, 0.2]; 100]);
        let live = trace_image(&scope, false, Look::Live);
        let reference = trace_image(&scope, false, Look::Reference);
        let n = VECTORSCOPE_CELLS;
        let (x, y) = Vectorscope::position(chroma([0.9, 0.2, 0.2]));
        let at = |img: &egui::ColorImage, dx: i32, dy: i32| {
            img.pixels[(y as i32 + dy) as usize * n + (x as i32 + dx) as usize]
        };
        let (l, t) = (at(&live, 0, 0), at(&reference, 0, 0));
        assert!(l.r() == l.g() && l.g() == l.b() && l.a() > 200, "{l:?}");
        let solid = (REFERENCE_OPACITY * 255.) as u8;
        assert!(t.a() >= solid - 2 && t.b() > t.r() + 40, "{t:?}");
        // Smoothed: the cloud spreads a little beside its cell, and the reference
        // covers it there; far off, both are clear.
        assert!(at(&live, 2, 0).a() > 0 && at(&reference, 2, 0).a() > 0);
        assert_eq!(at(&live, 20, 0), Color32::TRANSPARENT);
        assert_eq!(at(&reference, 20, 0), Color32::TRANSPARENT);
    }

    /// The scope's card drawn in a panel 330 points wide, with `events`.
    fn card_frame(ctx: &egui::Context, e: &mut Editor, events: Vec<egui::Event>) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                events,
                ..Default::default()
            },
            |ui| {
                crate::app::ui::shots::panel(ui.ctx(), 330., |ui| {
                    let frame = e.begin_edit_frame();
                    e.scope_cards(ui, true);
                    e.finish_edit_frame(frame, ui.ctx());
                });
            },
        );
        output.textures_delta.clear();
    }

    fn press(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn editor_with_the_scope(ctx: &egui::Context) -> Editor {
        let mut e = Editor::with_context(
            ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        card_frame(ctx, &mut e, vec![]);
        e
    }

    /// The "2×" in the scope's corner is a button: a click zooms, another goes
    /// back, and the scope's size stays as it was.
    #[test]
    fn the_zoom_button_toggles_the_zoom() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        let at = ctx
            .read_response(zoom_button_id())
            .expect("drawn")
            .rect
            .center();
        for zoomed in [true, false] {
            card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
            card_frame(&ctx, &mut e, vec![press(at, true)]);
            card_frame(&ctx, &mut e, vec![press(at, false)]);
            assert_eq!(e.view.vectorscope.zoomed, zoomed);
        }
        assert_eq!(e.view.vectorscope.side, DEFAULT_SIDE);
    }

    /// Dragging the card's bottom edge resizes the scope by the drag, no
    /// smaller than [`MIN_SIDE`] and no wider than the panel; a double-click
    /// puts it back, and the size is kept in the session only once changed.
    #[test]
    fn dragging_the_bottom_edge_resizes_the_scope() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        let drag = |e: &mut Editor, by: f32| {
            let from = ctx
                .read_response(resize_grip_id())
                .expect("drawn")
                .rect
                .center();
            let to = from + Vec2::new(0., by);
            card_frame(&ctx, e, vec![egui::Event::PointerMoved(from)]);
            card_frame(&ctx, e, vec![press(from, true)]);
            card_frame(
                &ctx,
                e,
                vec![egui::Event::PointerMoved(from + (to - from) / 2.)],
            );
            card_frame(&ctx, e, vec![egui::Event::PointerMoved(to)]);
            card_frame(&ctx, e, vec![press(to, false)]);
            card_frame(&ctx, e, vec![]);
        };
        let side = || DEFAULT_SIDE;
        drag(&mut e, -30.);
        assert_eq!(e.view.vectorscope.side, side() - 30);
        let grip = ctx.read_response(resize_grip_id()).unwrap().rect;
        drag(&mut e, -500.);
        assert_eq!(e.view.vectorscope.side, MIN_SIDE);
        // The card's edge, and the grip on it, follow the scope up.
        let higher = ctx.read_response(resize_grip_id()).unwrap().rect;
        assert!((grip.top() - higher.top() - f32::from(side() - 30 - MIN_SIDE)).abs() < 0.5);
        // The card's contents are 330 points less the padding either side.
        drag(&mut e, 500.);
        let widest = 330. - 2. * crate::app::ui::design::inset::ADJUSTMENT_CONTENT;
        assert_eq!(f32::from(e.view.vectorscope.side), widest);
        let session = e.view.vectorscope.to_session();
        assert_eq!(session.side, Some(widest as u16));
        let back = crate::app::develop::vectorscope::VectorscopeView::from_session(&session);
        assert_eq!(back, e.view.vectorscope);
        // A double-click goes back to the default, which the session leaves out.
        let at = ctx.read_response(resize_grip_id()).unwrap().rect.center();
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
        for _ in 0..2 {
            card_frame(&ctx, &mut e, vec![press(at, true)]);
            card_frame(&ctx, &mut e, vec![press(at, false)]);
        }
        assert_eq!(e.view.vectorscope.side, DEFAULT_SIDE);
        assert_eq!(e.view.vectorscope.to_session().side, None);
        assert!(!e.view.vectorscope.zoomed, "no click reached the scope");
    }

    /// The rim stays dark below a twentieth of a percent of the photo clipping in
    /// a hue, lights from there, and is fully lit at five percent.
    #[test]
    fn the_rim_lights_by_how_much_clips() {
        assert_eq!(clip_light(0.), None);
        assert_eq!(clip_light(0.0004), None);
        assert_eq!(clip_light(0.0005), Some(0.));
        let half = clip_light(0.005).unwrap();
        assert!((half - 0.5).abs() < 1e-4, "{half}");
        assert_eq!(clip_light(0.05), Some(1.));
        assert_eq!(clip_light(0.5), Some(1.));
    }

    /// The trace lights each cell by its pixels, smoothed, on a scale up to its
    /// busiest cells', so one flat color doesn't hide the rest; it is clear where there
    /// are none, and monochrome: red's cells are as neutral as gray's.
    #[test]
    fn the_trace_shows_sparse_colors_beside_a_flat_one() {
        let mut pixels = vec![[0.5f32; 3]; 10_000];
        pixels.extend([[0.9, 0.2, 0.2]; 100]);
        let scope = Vectorscope::of(&pixels);
        let image = trace_image(&scope, false, Look::Live);
        assert_eq!(image.size, [VECTORSCOPE_CELLS; 2]);
        let pixel = |rgb: [f32; 3]| {
            let (x, y) = Vectorscope::position(chroma(rgb));
            let last = VECTORSCOPE_CELLS - 1;
            image.pixels[(y as usize).min(last) * VECTORSCOPE_CELLS + (x as usize).min(last)]
        };
        let gray = pixel([0.5; 3]);
        let red = pixel([0.9, 0.2, 0.2]);
        assert!(gray.a() > 200, "{gray:?}");
        assert!(
            red.a() > 30,
            "a hundredth of the photo still shows: {red:?}"
        );
        for p in [gray, red] {
            assert!(p.r() == p.g() && p.g() == p.b(), "{p:?}");
        }
        assert_eq!(pixel([0., 1., 1.]), Color32::TRANSPARENT);
        // Zoomed, the middle half fills the image.
        assert_eq!(
            trace_image(&scope, true, Look::Live).size,
            [VECTORSCOPE_CELLS / 2; 2]
        );
        // An empty scope is clear.
        let empty = trace_image(&Vectorscope::of(&[]), false, Look::Live);
        assert!(empty.pixels.iter().all(|p| *p == Color32::TRANSPARENT));
    }

    /// A synthetic photo of linear camera RGB: skin, sky, foliage, a gray ramp and
    /// a strip of every hue, with a little deterministic noise; with `flower`, a
    /// vivid red flower in place of the strip, which clips.
    fn scene(flower: bool) -> std::sync::Arc<crate::camera_data::CameraImage> {
        let (width, height) = (240u32, 160u32);
        let metadata = crate::camera_data::Metadata {
            width,
            height,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let pixels = (0..width * height)
            .map(|i| {
                let (x, y) = (
                    (i % width) as f32 / width as f32,
                    (i / width) as f32 / height as f32,
                );
                let n = 1. + 0.25 * noise();
                let (fx, fy) = (x - 0.75, y - 0.3);
                let base: [f32; 3] = if flower && fx * fx + fy * fy * 2.25 < 0.01 {
                    [0.9, 0.03, 0.05]
                } else if flower && y < 0.12 {
                    [0.12, 0.22, 0.5]
                } else if y < 0.12 {
                    // Every hue, at full saturation.
                    let h = x * 6.;
                    let c = |k: f32| (((h + k) % 6. - 3.).abs() - 1.).clamp(0., 1.);
                    [c(0.), c(4.), c(2.)].map(|v| 0.05 + 0.4 * v)
                } else if x < 0.45 {
                    // Skin, lit from the side.
                    let l = 0.5 + 0.5 * x / 0.45;
                    [0.56, 0.3, 0.19].map(|v| v * l)
                } else if y < 0.5 {
                    [0.12, 0.22, 0.5]
                } else if y < 0.8 {
                    [0.08, 0.17, 0.04]
                } else {
                    [x * 0.6; 3]
                };
                base.map(|v| v * n)
            })
            .collect();
        std::sync::Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels,
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
        })
    }

    /// The histogram and the vectorscope under it as Develop's right panel draws
    /// them, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): a typical photo,
    /// zoomed, without the skin tone line, in the narrowest panel, dragged to its
    /// smallest and to the panel's width, and with no photo yet.
    #[test]
    fn shots_of_the_vectorscope() {
        use crate::app::develop::vectorscope::VectorscopeView;
        let shown = VectorscopeView {
            shown: true,
            ..Default::default()
        };
        for (name, width, view, photo) in [
            ("vectorscope", 330., shown, true),
            ("vectorscope-pointer", 330., shown, true),
            ("vectorscope-clipping", 330., shown, true),
            ("vectorscope-reference", 330., shown, true),
            (
                "vectorscope-zoomed",
                300.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-no-skin-line",
                300.,
                VectorscopeView {
                    skin_line: false,
                    ..shown
                },
                true,
            ),
            ("vectorscope-narrow", 300., shown, true),
            (
                "vectorscope-smallest",
                330.,
                VectorscopeView {
                    side: MIN_SIDE,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-widest",
                330.,
                VectorscopeView {
                    side: 400,
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            ("vectorscope-no-photo", 300., shown, false),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(width + 20., 560.),
                move |e, _| {
                    e.module = crate::app::Module::Develop;
                    e.view.vectorscope = view;
                    if !photo {
                        return;
                    }
                    let image = scene(name == "vectorscope-clipping");
                    e.document.metadata = Some(image.metadata.clone());
                    e.document.set_image(image.clone());
                    let recipe = e.effective_recipe();
                    let recipe = recipe.checked().unwrap();
                    let out = crate::develop::render(
                        &image,
                        &recipe,
                        512,
                        rawmakase_cancel::Cancel::NEVER,
                    )
                    .unwrap();
                    e.preview.histogram = out.histogram();
                    if name == "vectorscope-reference" {
                        // A reference with another white balance and more vibrance: its
                        // trace sits apart from the edit's.
                        let reference = crate::model::recipe::Recipe {
                            temperature: 4300.,
                            vibrance: 0.3,
                            ..e.effective_recipe()
                        };
                        e.show_reference(crate::catalog::PhotoId(9), scene(false), reference);
                        let start = std::time::Instant::now();
                        while e.reference_scope.shown(e.reference_scope_due()).is_none() {
                            assert!(start.elapsed().as_secs() < 20, "no reference scope");
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                    if name == "vectorscope-pointer" {
                        // The pointer on the skin, a fifth of the way across.
                        let (x, y) = (out.width / 5, out.height / 2);
                        e.view.readout.shown = Some(out.pixels[(y * out.width + x) as usize]);
                    }
                    // The worker's first scope, before the shot draws.
                    let start = std::time::Instant::now();
                    while e.vectorscope.shown(e.vectorscope_due()).is_none() {
                        assert!(start.elapsed().as_secs() < 20, "no vectorscope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                },
                move |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        let frame = e.begin_edit_frame();
                        e.scope_cards(ui, photo);
                        e.finish_edit_frame(frame, ctx);
                    });
                },
            );
        }
    }

    /// Develop's whole window with the vectorscope shown under the histogram, to
    /// judge its weight beside the photo and panels, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]). It drives its own harness, as the whole window
    /// draws from a `Ui`.
    #[test]
    fn shots_of_develop_with_the_vectorscope() {
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("the shots folder");
        let mut editor: Option<Editor> = None;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(1440., 900.))
            .with_pixels_per_point(2.)
            .wgpu()
            .build_ui(move |ui| {
                let e = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                    crate::app::ui::icons::install(ui.ctx());
                    let session = crate::app::preferences::session::Session::default();
                    let mut e = Editor::with_context(ui.ctx(), None, session, None);
                    e.module = crate::app::Module::Develop;
                    e.view.vectorscope.shown = true;
                    e.document.opened_at("/photos/Portrait.ARW".into());
                    let image = scene(false);
                    e.document.metadata = Some(image.metadata.clone());
                    e.document.set_image(image.clone());
                    let recipe = e.effective_recipe();
                    let recipe = recipe.checked().unwrap();
                    let out = crate::develop::render(
                        &image,
                        &recipe,
                        512,
                        rawmakase_cancel::Cancel::NEVER,
                    )
                    .unwrap();
                    e.preview.histogram = out.histogram();
                    let photo = egui::ColorImage::from_rgb(
                        [out.width as usize, out.height as usize],
                        &out.rgb8(),
                    );
                    e.preview.texture = Some(
                        ui.ctx()
                            .load_texture("photo", photo, egui::TextureOptions::LINEAR)
                            .into(),
                    );
                    let start = std::time::Instant::now();
                    while e.vectorscope.shown(e.vectorscope_due()).is_none() {
                        assert!(start.elapsed().as_secs() < 20, "no vectorscope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    e
                });
                e.draw(ui);
            });
        harness.run_steps(6);
        let image = harness.render().expect("wgpu could not draw the shot");
        image
            .save(dir.join("develop-with-vectorscope.png"))
            .expect("the shot");
    }
}
