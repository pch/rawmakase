//! The vectorscope's card under the histogram: the whole photo's chroma as a
//! one-color trace, with a Reference View photo's in orange beside it
//! ([`ReferenceLook`]), on a quiet graticule: a plain rim, a short tick of each primary's and secondary's color on it keying its
//! direction, a mark at the neutral centre and the skin tone line. While the
//! pointer is over the photo, a ring marks where the pixel under it lands, and
//! numbered crosshairs mark the sample points
//! ([`crate::app::develop::sample_points`]). It
//! has no color bar boxes: a photo is never a test signal, and sRGB output can't
//! break broadcast limits, so they would only be clutter. Its menu shows the
//! line, zooms to twice the scale, picks how a reference draws or hides the
//! scope. Two buttons in its top right corner zoom and place sample points,
//! and dragging the card's bottom edge resizes it.
//!
//! While a mask is selected, the trace is of what the mask selects, over the rest
//! of the photo's trace drawn dimly behind ([`BACKDROP_LIGHT`]), and the mask's
//! name sits in the top left corner, so the scope never changes without
//! saying why.
use super::contour;
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::develop::vectorscope::{DEFAULT_SIDE, MIN_SIDE};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::icons::{self, Icon};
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
/// The mask's name in the scope's corner, by its id, so a test can find it.
/// The sample point button's id, for tests and shots.
pub(in crate::app) fn sample_button_id() -> egui::Id {
    egui::Id::new("vectorscope sample points")
}
/// The id of the scope's mark for the sample point in `slot`, for tests.
pub(in crate::app) fn sample_marker_id(slot: usize) -> egui::Id {
    egui::Id::new(("vectorscope sample point", slot))
}
pub(in crate::app) fn mask_label_id() -> egui::Id {
    egui::Id::new("vectorscope-mask")
}
/// How bright the rest of the photo's trace is behind a mask's: enough to place
/// the selection among the photo's colors, too dim to be taken for it.
const BACKDROP_LIGHT: f32 = 0.3;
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

/// The trace's light in each of `scope`'s cells, 0 to 1, row by row: how many
/// pixels the cell holds, smoothed, on a logarithmic scale up to its busiest
/// cells'. The edit's trace is drawn from it, and the reference's lines are
/// traced on it, so a reference identical to the edit lines up with its trace.
fn trace_light(scope: &Vectorscope) -> Vec<f32> {
    let n = VECTORSCOPE_CELLS;
    // Smoothed, as a density estimate: the cloud's shape, not each sample's
    // cell, which at this grid's size is mostly the sampling's own speckle.
    let mut cells = box_blur(&box_blur(scope.cells(), n), n);
    let full = busiest(&cells);
    let ln_scale = (1. + TRACE_GAIN).ln();
    for d in &mut cells {
        *d = if *d > 0. && full > 0. {
            ((1. + TRACE_GAIN * *d / full).ln() / ln_scale).min(1.)
        } else {
            0.
        };
    }
    cells
}

/// The trace of `scope` as an image the size of its grid, or of its middle half
/// `zoomed`: each cell's [`trace_light`] in a light gray ([`gray_image`]).
pub(in crate::app) fn trace_image(scope: &Vectorscope, zoomed: bool) -> egui::ColorImage {
    gray_image(&trace_light(scope), zoomed)
}
/// The trace light `light` as an image the size of the grid, or of its middle
/// half `zoomed`, in a light gray. Premultiplied, so it adds light over the well
/// behind it.
fn gray_image(light: &[f32], zoomed: bool) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let light = light[row * n + col];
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
/// The live trace's gray.
const LIVE_GRAY: f32 = 0.9;

/// The Reference View photo's colors as contour lines, as a map draws heights,
/// traced on the light its own trace would have ([`trace_light`]): one along
/// its faint visible edge ([`EXTENT_LIGHT`]) and one around where it is bright
/// ([`CORE_LIGHT`]). Lines drawn over the edit's trace hide almost none of it,
/// so both read at once, overlapping or apart, and the edit is matched to the
/// reference by moving its cloud into the lines; a reference identical to the
/// edit lines up with its trace. Each line is in cells of the full grid
/// ([`contour`]), so one set serves both zooms.
#[derive(Clone)]
pub(in crate::app) struct ReferenceLines {
    /// The extent's lines, then the core's.
    rings: [Vec<Vec<[f32; 2]>>; 2],
    /// The reference's [`trace_light`], which [`ReferenceLook::Color`] blends
    /// with the edit's.
    light: std::sync::Arc<[f32]>,
}

/// How the edit's trace and the Reference View photo's are drawn, chosen from
/// the scope's menu. In both, the reference is in [`REFERENCE_INK`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum ReferenceLook {
    /// The edit's trace in [`LIVE_AZURE`], always, and a reference's in
    /// [`REFERENCE_INK`], blended as the histogram's channels are: white
    /// where both hold as much, so a match shows as the cloud turning white
    /// ([`color_image`]).
    #[default]
    Color,
    /// The edit's trace in [`LIVE_GRAY`], and a reference as contour lines
    /// over it ([`ReferenceLines`]).
    Outline,
}
/// The edit's trace in [`ReferenceLook::Color`]: a light azure, near the
/// gray it replaces, and opposite the reference's orange, so the two blend to
/// white. About as bright as [`REFERENCE_INK`] (a Rec. 709 luminance of 0.77
/// to its 0.72), so neither photo outshines the other.
const LIVE_AZURE: [f32; 3] = [0.56, 0.81, 1.];

/// The edit's trace light `live` and the reference's `reference`, if one
/// shows, as an image the size of the grid or of its middle half `zoomed`.
/// Each cell is as bright as the stronger photo's light there. Its color goes
/// from [`LIVE_AZURE`] where only the edit holds colors, through
/// [`LIVE_GRAY`] where both hold as much, to [`REFERENCE_INK`] where only the
/// reference does, by how far apart their lights are. Premultiplied, as
/// [`trace_image`] is.
fn color_image(live: &[f32], reference: Option<&[f32]>, zoomed: bool) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let i = row * n + col;
            let (l, r) = (live[i], reference.map_or(0., |t| t[i]));
            let light = l.max(r);
            if light <= 0. {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            // From -1, the reference's alone, to 1, the edit's alone.
            let balance = (l - r) / light;
            let (ink, t) = if balance >= 0. {
                (LIVE_AZURE, balance)
            } else {
                (REFERENCE_INK, -balance)
            };
            let rgb = std::array::from_fn::<f32, 3, _>(|c| LIVE_GRAY + (ink[c] - LIVE_GRAY) * t);
            let [r8, g8, b8] = rgb.map(|v| (v * light * 255. + 0.5) as u8);
            pixels.push(Color32::from_rgba_premultiplied(
                r8,
                g8,
                b8,
                (light * 255. + 0.5) as u8,
            ));
        }
    }
    egui::ColorImage::new([size, size], pixels)
}
/// The trace's light the extent's line runs at: where a trace first shows
/// plainly against the well, so the line follows the cloud's visible edge.
const EXTENT_LIGHT: f32 = 0.15;
/// The trace's light the core's line runs at: around the bright heart of the
/// cloud, where most of the photo's pixels lie.
const CORE_LIGHT: f32 = 0.6;
/// The reference's color in either look: a light orange. As lines,
/// white would vanish where they cross the trace's own white, which is where
/// the two are compared; gold reads over the trace and the well alike, apart
/// from the skin tone line's darker brown. In color, it is opposite the
/// edit's azure.
const REFERENCE_INK: [f32; 3] = [1., 0.68, 0.34];

/// The contour lines of `scope`'s trace light, each rounded once, which takes
/// off the grid's steps without pulling the line in from the edge it follows.
fn reference_lines(scope: &Vectorscope) -> ReferenceLines {
    let light: std::sync::Arc<[f32]> = trace_light(scope).into();
    let rings = [EXTENT_LIGHT, CORE_LIGHT].map(|level| {
        contour::isolines(&light, VECTORSCOPE_CELLS, level)
            .into_iter()
            .filter(|line| contour::area(line) >= SMALLEST_RING)
            .map(|line| contour::rounded(line, 1))
            .collect()
    });
    ReferenceLines { rings, light }
}
/// The least area a reference line encloses, in cells: smaller rings are a
/// few stray pixels, too small to aim at.
const SMALLEST_RING: f32 = 6.;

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

/// The rest of the photo behind a mask's trace, as [`trace_image`] draws it, made
/// again only for another measurement or zoom; `None` without a mask.
fn backdrop_texture(
    ctx: &egui::Context,
    measured: &crate::app::develop::vectorscope::Measured,
    zoomed: bool,
) -> Option<egui::TextureHandle> {
    let rest = measured.rest()?;
    let made = (measured.attempt(), zoomed);
    Some(cached_texture(ctx, "vectorscope-backdrop", made, || {
        trace_image(rest, zoomed)
    }))
}

/// The trace drawn: the edit's trace light `live`, of measurement `attempt`, in
/// color blended with the reference's light, if one shows ([`color_image`]), or
/// in gray with the reference drawn as an outline ([`gray_image`]).
fn trace_texture(
    ctx: &egui::Context,
    attempt: u64,
    live: &[f32],
    reference: Option<&std::sync::Arc<[f32]>>,
    look: ReferenceLook,
    zoomed: bool,
) -> egui::TextureHandle {
    let reference = reference.filter(|_| look == ReferenceLook::Color);
    // The reference's light by its allocation, made once per measurement of it.
    let made = (
        attempt,
        reference.map(|r| r.as_ptr() as usize),
        look,
        zoomed,
    );
    cached_texture(ctx, "vectorscope", made, || match look {
        ReferenceLook::Color => color_image(live, reference.map(|r| &r[..]), zoomed),
        ReferenceLook::Outline => gray_image(live, zoomed),
    })
}

/// The texture `name` holds of what `made` names, `make` making it again into the
/// same texture once `made` changes: a slider drag replaces the trace each frame,
/// and a texture allocated anew each time would be freed only later.
fn cached_texture<K>(
    ctx: &egui::Context,
    name: &str,
    made: K,
    make: impl FnOnce() -> egui::ColorImage,
) -> egui::TextureHandle
where
    K: PartialEq + Clone + Send + Sync + 'static,
{
    let id = egui::Id::new(name);
    let kept = ctx.data(|d| d.get_temp::<(K, egui::TextureHandle)>(id));
    if let Some((_, texture)) = kept.as_ref().filter(|(k, _)| *k == made) {
        return texture.clone();
    }
    let options = egui::TextureOptions::LINEAR;
    let texture = match kept {
        Some((_, mut texture)) => {
            texture.set(make(), options);
            texture
        }
        None => ctx.load_texture(name, make(), options),
    };
    ctx.data_mut(|d| d.insert_temp(id, (made, texture.clone())));
    texture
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
/// A sample point's mark on the scope: a crosshair, white on a dark edge so it
/// reads on any trace, with its `number` above and right of it; larger while
/// it is `lit`, hovered here or on the photo.
fn point_marker(painter: &egui::Painter, at: Pos2, number: usize, lit: bool) {
    let dark = Color32::from_black_alpha(150);
    let light = Color32::from_white_alpha(if lit { 255 } else { 240 });
    let arm = if lit { POINT_ARM + 2. } else { POINT_ARM };
    let width = if lit { 1.6 } else { 1.2 };
    for (width, ink) in [(width + 1.8, dark), (width, light)] {
        for axis in [Vec2::X, Vec2::Y] {
            painter.line_segment([at - axis * arm, at + axis * arm], Stroke::new(width, ink));
        }
    }
    let corner = at + Vec2::new(POINT_ARM - 1., -(POINT_ARM - 1.));
    crate::app::develop::sample_points::number(painter, corner, number);
}
/// How far a sample point's crosshair reaches either side of its color, in
/// points.
const POINT_ARM: f32 = 4.;

/// A sample point's trail, `strength` strong (1 while a gesture is held, less
/// as it fades): a faint dot where its color was before the gesture and a
/// line from there to the crosshair at `to`. Nothing when it hasn't moved.
fn trail_line(painter: &egui::Painter, from: Pos2, to: Pos2, strength: f32) {
    if from.distance(to) < 2. {
        return;
    }
    let dark = Color32::from_black_alpha((90. * strength) as u8);
    let light = Color32::from_white_alpha((150. * strength) as u8);
    // The line stops short of the crosshair, which marks its end.
    let end = to + (from - to).normalized() * (POINT_ARM * 0.6).min(from.distance(to));
    for (width, ink) in [(2.5, dark), (1., light)] {
        painter.line_segment([from, end], Stroke::new(width, ink));
    }
    // A dot, not a ring, which marks the pixel under the pointer.
    painter.circle_filled(from, 2.5, dark);
    painter.circle_filled(from, 1.75, light);
}

/// What a sample point's hover says: its number, its Melissa RGB, as the
/// readout under the histogram reads the pointer's, and its hue angle on the
/// scope, with how far it lies from the skin tone line when near it.
fn point_values(number: usize, rgb: [f32; 3]) -> String {
    use crate::app::develop::readout::{melissa_percent, text};
    let [cb, cr] = chroma(rgb);
    let hue = if cb.hypot(cr) < NEUTRAL_CHROMA {
        "Neutral".to_owned()
    } else {
        let angle = cr.atan2(cb).to_degrees().rem_euclid(360.);
        // From the skin tone line, -180° to 180°: more is toward yellow.
        let off = (angle - SKIN_TONE_DEGREES + 180.).rem_euclid(360.) - 180.;
        if off.abs() < 0.5 {
            format!("Hue angle {angle:.0}°, on the skin tone line")
        } else if off.abs() <= 45. {
            let way = if off > 0. { "yellow" } else { "red" };
            format!(
                "Hue angle {angle:.0}°, {:.0}° from the skin tone line toward {way}",
                off.abs()
            )
        } else {
            format!("Hue angle {angle:.0}°")
        }
    };
    format!(
        "Sample point {number}\n{}\n{hue}",
        text(melissa_percent(rgb))
    )
}
/// The chroma below which a sample point is called neutral rather than given
/// a hue: about a hundredth of the way from the centre to a primary.
const NEUTRAL_CHROMA: f32 = 0.005;

/// The side of the scope's buttons, in points, as the panels' tool buttons.
const BUTTON: f32 = 22.;
/// The side of an icon on a scope button, in points.
const ICON: f32 = 14.;

/// A toggle at `rect`, drawn as the panels' tool buttons are
/// ([`crate::app::develop::tools::targeted_tool::target_button`]): bare at
/// rest, outlined under the pointer and pressed while `on`. Returns whether it
/// was clicked and the ink for its label.
fn corner_toggle(
    ui: &egui::Ui,
    rect: Rect,
    id: egui::Id,
    on: bool,
    name: &str,
    tip: &str,
) -> (bool, Color32) {
    let palette = theme::palette(ui.ctx());
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, name)
    });
    let hovered = response.hovered() && ui.is_enabled();
    let fill = if on {
        palette.tone(Tone::PRESSED)
    } else if hovered {
        palette.tone(Tone::OUTLINE)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, radius::CONTROL, fill);
    let ink = palette.tone(if !ui.is_enabled() {
        Tone::DISABLED
    } else if on || hovered {
        Tone::STRONG
    } else {
        Tone::LABEL
    });
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    (response.clicked(), ink)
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
        // Its hover text is given once the sample points are drawn, which give
        // their own over them.
        let response = ui.interact(plot, ui.id().with("vectorscope"), Sense::click());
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
        // The edit's trace light, made once per measurement.
        let light = self.vectorscope.trace(due.clone(), |scope| {
            std::sync::Arc::<[f32]>::from(trace_light(scope))
        });
        let reference = self.reference_scope_due();
        let lines = self.reference_scope.trace(reference, reference_lines);
        let clipped = light
            .is_some()
            .then(|| self.vectorscope.clipped())
            .flatten();
        // The trace, and with a mask: which one, whether it selects anything, and
        // the rest of the photo to draw behind it.
        let measured = light.as_ref().and(self.vectorscope.shown(due));
        let trace = measured.zip(light.as_ref()).map(|(m, light)| {
            let reference = lines.as_ref().map(|l| &l.light);
            let (look, zoomed) = (view.reference_look, view.zoomed);
            trace_texture(&ctx, m.attempt(), light, reference, look, zoomed)
        });
        let isolated = measured.and_then(|m| {
            let mask = m.mask()?;
            let backdrop = backdrop_texture(&ctx, m, view.zoomed);
            Some((mask, m.scope().weight() >= 1., backdrop))
        });
        // Each image spans Cb ±0.5, or its middle half zoomed: the same size.
        let shown = Rect::from_center_size(centre, Vec2::splat(plot.width() * INSET));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        if let Some((.., Some(backdrop))) = &isolated {
            let tint = Color32::WHITE.gamma_multiply(BACKDROP_LIGHT);
            painter.image(backdrop.id(), shown, uv, tint);
        }
        if let Some(texture) = &trace {
            painter.image(texture.id(), shown, uv, Color32::WHITE);
        }
        if let Some((_, false, _)) = isolated {
            let galley = painter.layout(
                "This mask selects nothing".into(),
                egui::FontId::proportional(text::SMALL),
                palette.tone(Tone::MUTED),
                rim * 1.6,
            );
            let at = centre - galley.size() / 2. + Vec2::new(0., rim * 0.35);
            painter.galley(at, galley, Color32::PLACEHOLDER);
        }
        // In Reference View, the reference's lines over the trace, clipped to
        // where the trace is drawn: the full grid spans Cb ±0.5, twice as wide
        // zoomed.
        if let Some(lines) = lines {
            let grid = plot.width() * INSET * if view.zoomed { 2. } else { 1. };
            let n = VECTORSCOPE_CELLS as f32;
            let at = |[x, y]: [f32; 2]| centre + (Vec2::new(x, y) / n - Vec2::splat(0.5)) * grid;
            let painter = painter.with_clip_rect(shown.intersect(plot));
            let [extent, core] = &lines.rings;
            let drawn = match view.reference_look {
                ReferenceLook::Outline => vec![(extent, 1., 0.55), (core, 1.5, 0.95)],
                ReferenceLook::Color => vec![],
            };
            for (rings, width, alpha) in drawn {
                for ring in rings {
                    let points: Vec<Pos2> = ring.iter().copied().map(at).collect();
                    // No dark edge under it: on the trace's own edge, one would
                    // read as a border around the cloud.
                    painter.add(egui::Shape::line(
                        points,
                        Stroke::new(width, color(REFERENCE_INK, alpha)),
                    ));
                }
            }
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
        // Each sample point where its color lands: a numbered crosshair, unlike
        // the pointer's ring, so the two never read as one. While a gesture is
        // held, and a moment after, a trail leads from where it was before.
        let colors = self.sample_point_colors();
        let held = self.document.edit.history().in_gesture();
        let now = ui.input(|i| i.time);
        let trails = self.view.sample_points.trail(&colors, held, now);
        if trails.iter().any(|t| t.strength < 1.) {
            ui.ctx().request_repaint();
        }
        for trail in &trails {
            let Some(&(_, rgb)) = colors.iter().find(|(slot, _)| *slot == trail.slot) else {
                continue;
            };
            trail_line(
                &painter,
                point(chroma(trail.from)),
                point(chroma(rgb)),
                trail.strength,
            );
        }
        let mut hovered = None;
        for &(slot, rgb) in &colors {
            let at = point(chroma(rgb));
            point_marker(&painter, at, slot + 1, self.view.sample_points.lit(slot));
            let reach = Rect::from_center_size(at, Vec2::splat(2. * POINT_ARM + space::XS));
            let marker = ui.interact(
                reach.intersect(plot),
                sample_marker_id(slot),
                Sense::hover(),
            );
            marker.widget_info(|| {
                let name = format!("Sample point {}", slot + 1);
                egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), name)
            });
            if marker.hovered() {
                hovered = Some(slot);
                marker.on_hover_text(point_values(slot + 1, rgb));
            }
        }
        if hovered != self.view.sample_points.scope_hover {
            self.view.sample_points.scope_hover = hovered;
        }
        let response = if hovered.is_none() {
            response.on_hover_text(
                "Vectorscope of the whole photo, or of what the selected mask selects: \
                 hue around the circle, saturation out from the centre, in Rec. 709. \
                 Ticks of color on the rim key each direction; the rim lights where \
                 colors clip; the line marks skin tones, a ring the pixel under the \
                 pointer, and numbered crosshairs the sample points. In Reference View, \
                 the reference photo's colors show in orange: in color, blended with \
                 this photo's azure, white where both match; as an outline, lines \
                 around them.",
            )
        } else {
            response
        };
        // Drawn after the scope's own area, so its clicks stay the buttons'.
        self.vectorscope_buttons(ui, row);
        if let Some((mask, ..)) = isolated {
            let reach = rim + 1. + KEY_LENGTH;
            self.vectorscope_mask_label(ui, row, mask, (centre, reach));
        }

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
            if menu_item(ui, "Selected Mask Only", "", true, view.mask_only) {
                view.mask_only = !view.mask_only;
                ui.close();
            }
            menu_separator(ui);
            let tool = self.view.is(Tool::SamplePoints);
            if menu_item(ui, "Place Sample Points", "", true, tool) {
                self.toggle_sample_points();
                ui.close();
            }
            let any = !self.view.sample_points.is_empty();
            if menu_item(ui, "Clear Sample Points", "", any, false) {
                self.view.sample_points.clear();
                ui.close();
            }
            menu_separator(ui);
            let view = &mut self.view.vectorscope;
            for (label, look) in [
                ("Reference in Color", ReferenceLook::Color),
                ("Reference as Outline", ReferenceLook::Outline),
            ] {
                if menu_item(ui, label, "", true, view.reference_look == look) {
                    view.reference_look = look;
                    ui.close();
                }
            }
            menu_separator(ui);
            if menu_item(ui, "Hide Vectorscope", "", true, false) {
                self.show_vectorscope(false);
                ui.close();
            }
        });
        if response.double_clicked() {
            self.view.vectorscope.zoomed = !self.view.vectorscope.zoomed;
        }
        (side, widest)
    }

    /// The scope's buttons, in the top right of its `row`: the sample point
    /// tool's crosshair in the corner, and "2×" beside it. They are drawn as
    /// the panels' tool buttons are, bare until hovered and pressed while on,
    /// so they stay quiet beside the trace.
    fn vectorscope_buttons(&mut self, ui: &mut egui::Ui, row: Rect) {
        let size = Vec2::splat(BUTTON);
        let sample = Rect::from_min_size(row.right_top() - Vec2::new(BUTTON, 0.), size);
        let zoom = sample.translate(Vec2::new(-(BUTTON + space::XXS), 0.));

        let zoomed = self.view.vectorscope.zoomed;
        let tip = if zoomed {
            "Back to the full scale"
        } else {
            "Zoom 2×: twice the scale, for the low saturations most photos have"
        };
        let (clicked, ink) = corner_toggle(ui, zoom, zoom_button_id(), zoomed, "Zoom 2×", tip);
        let font = egui::FontId::proportional(text::SMALL);
        ui.painter()
            .text(zoom.center(), egui::Align2::CENTER_CENTER, "2×", font, ink);
        if clicked {
            self.view.vectorscope.zoomed = !zoomed;
        }

        let open = self.view.is(Tool::SamplePoints);
        let tip = if open {
            "Done placing sample points; they stay in the scope. Escape does the same"
        } else {
            "Sample points: click the photo to mark up to four colors, such as a \
             cheek, and follow them in the scope as you edit. Drag one to move it, \
             Alt-click it to remove it"
        };
        let name = "Place Sample Points";
        let (clicked, ink) = corner_toggle(ui, sample, sample_button_id(), open, name, tip);
        icons::paint_at(ui.painter(), Icon::Crosshair, sample.center(), ICON, ink);
        if clicked {
            self.toggle_sample_points();
        }
    }

    /// The name of `mask`, whose selection the scope shows, in the top left of
    /// the scope's `row`, across from its buttons and quieter: it says what the
    /// trace is, and is no control. A long name is cut short with an
    /// ellipsis, clear of `circle`, the rim and its keys by their centre and
    /// reach; the hover shows it whole.
    fn vectorscope_mask_label(
        &self,
        ui: &mut egui::Ui,
        row: Rect,
        mask: usize,
        (centre, reach): (Pos2, f32),
    ) {
        let Some(group) = self.document.edit.recipe().masks.get(mask) else {
            return;
        };
        let name = crate::app::develop::tools::mask_tool::mask_name(group, mask);
        let palette = theme::palette(ui.ctx());
        let pad = Vec2::new(2. * space::XS, space::XXS);
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.clone(),
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::MUTED),
        );
        // The widest it can be with its bottom right corner outside the circle.
        let height = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(text::SMALL)));
        // Centred on the buttons' row across from it.
        let top = row.top() + ((BUTTON - height - pad.y) / 2.).max(0.);
        let below = centre.y - (top + height + pad.y);
        let beside = (reach * reach - below.max(0.).powi(2)).max(0.).sqrt();
        let widest = (centre.x - beside - space::XXS - row.left()).max(0.) - pad.x;
        job.wrap = egui::text::TextWrapping::truncate_at_width(widest.max(height * 2.));
        let galley = ui.painter().layout_job(job);
        let size = galley.size() + pad;
        let rect = Rect::from_min_size(egui::pos2(row.left(), top), size);
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(Tone::CARD));
        ui.painter().galley(
            rect.center() - galley.size() / 2.,
            galley,
            Color32::PLACEHOLDER,
        );
        let response = ui.interact(rect, mask_label_id(), Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), &name)
        });
        response.on_hover_text(format!(
            "Only what {name} selects; the rest of the photo is the dim trace \
             behind. Turn off Selected Mask Only in the scope's menu to see the \
             whole photo."
        ));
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

    /// The reference is drawn as closed lines around where its colors lie: the
    /// core inside the extent, both around the cloud, and none for an empty
    /// photo.
    #[test]
    fn the_reference_is_lines_around_its_colors() {
        let mut pixels = vec![[0.9, 0.2, 0.2]; 100];
        pixels.extend([[0.85, 0.25, 0.2]; 100]);
        let scope = Vectorscope::of(&pixels);
        let lines = reference_lines(&scope);
        let (x, y) = Vectorscope::position(chroma([0.88, 0.22, 0.2]));
        let reach = |rings: &Vec<Vec<[f32; 2]>>| {
            assert!(!rings.is_empty());
            rings
                .iter()
                .flatten()
                .map(|[px, py]| ((px - x).powi(2) + (py - y).powi(2)).sqrt())
                .fold(0f32, f32::max)
        };
        for rings in lines.rings.iter() {
            assert!(rings.iter().all(|r| r.first() == r.last()), "closed");
        }
        let (extent, core) = (reach(&lines.rings[0]), reach(&lines.rings[1]));
        assert!(core < extent && extent < 20., "{core} < {extent}");
        let empty = reference_lines(&Vectorscope::of(&[]));
        assert!(empty.rings.iter().all(Vec::is_empty));
    }

    /// On a reference identical to the edit, the lines run along the trace's
    /// own light: the outer one at its faint visible edge, the inner one where
    /// it is bright, not outside the cloud with dark well between.
    #[test]
    fn an_identical_reference_lines_up_with_the_trace() {
        // A cloud of skin tones, spread by deterministic noise.
        let mut seed = 7u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let pixels: Vec<[f32; 3]> = (0..20_000)
            .map(|_| {
                let (a, b) = (noise() + noise(), noise() + noise());
                [0.75 + 0.12 * a, 0.5 + 0.1 * b, 0.4 + 0.05 * a]
            })
            .collect();
        let scope = Vectorscope::of(&pixels);
        let trace = trace_image(&scope, false);
        let n = VECTORSCOPE_CELLS;
        // The trace's light at a point in cells, as its texture is filtered.
        let light = |[x, y]: [f32; 2]| {
            let (x, y) = (x - 0.5, y - 0.5);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let at =
                |c: f32, r: f32| f32::from(trace.pixels[r as usize * n + c as usize].a()) / 255.;
            let top = at(x0, y0) * (1. - fx) + at(x0 + 1., y0) * fx;
            let bottom = at(x0, y0 + 1.) * (1. - fx) + at(x0 + 1., y0 + 1.) * fx;
            top * (1. - fy) + bottom * fy
        };
        let lines = reference_lines(&scope);
        for (rings, want) in lines.rings.iter().zip([0.15, 0.6]) {
            let points: Vec<[f32; 2]> = rings.iter().flatten().copied().collect();
            assert!(!points.is_empty());
            let mean = points.iter().map(|p| light(*p)).sum::<f32>() / points.len() as f32;
            assert!((mean - want).abs() < 0.04, "at {want}: {mean}");
        }
    }

    /// In color, the edit's trace is azure with no reference; with one, a
    /// color only the reference has is orange, one both hold as much of is the
    /// gray, and each is as bright as the stronger photo's light.
    #[test]
    fn in_color_the_edit_is_azure_the_reference_orange_and_a_match_white() {
        let n = VECTORSCOPE_CELLS;
        let mut live = vec![0f32; n * n];
        let mut reference = vec![0f32; n * n];
        // Cells: the edit's alone, the reference's alone, both alike, and the
        // edit's at half the reference's light.
        let cells = [(10, 10), (20, 20), (30, 30), (40, 40)];
        live[10 * n + 10] = 1.;
        reference[20 * n + 20] = 1.;
        live[30 * n + 30] = 0.8;
        reference[30 * n + 30] = 0.8;
        live[40 * n + 40] = 0.5;
        reference[40 * n + 40] = 1.;
        let rgb = |image: &egui::ColorImage, (row, col): (usize, usize)| {
            let p = image.pixels[row * n + col];
            (
                [p.r(), p.g(), p.b()].map(|v| f32::from(v) / 255.),
                f32::from(p.a()) / 255.,
            )
        };
        let near =
            |a: [f32; 3], b: [f32; 3], k: f32| (0..3).all(|c| (a[c] - b[c] * k).abs() < 0.01);
        let alone = color_image(&live, None, false);
        assert!(near(rgb(&alone, cells[0]).0, LIVE_AZURE, 1.));
        assert_eq!(rgb(&alone, cells[1]).1, 0., "clear where neither is");
        let both = color_image(&live, Some(&reference), false);
        assert!(near(rgb(&both, cells[0]).0, LIVE_AZURE, 1.));
        assert!(near(rgb(&both, cells[1]).0, REFERENCE_INK, 1.));
        let (matched, light) = rgb(&both, cells[2]);
        assert!(near(matched, [LIVE_GRAY; 3], 0.8) && (light - 0.8).abs() < 0.01);
        // Half the reference's light: halfway from the gray to orange, at the
        // reference's brightness.
        let halfway = std::array::from_fn(|c| (LIVE_GRAY + REFERENCE_INK[c]) / 2.);
        assert!(near(rgb(&both, cells[3]).0, halfway, 1.));
        assert_eq!(color_image(&live, None, true).size, [n / 2; 2]);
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

    /// The crosshair beside "2×" opens the sample point tool, and a second
    /// click puts it away; the two are alike, side by side. Hiding
    /// the scope puts the tool away too, and leaves the points.
    #[test]
    fn the_sample_button_opens_the_sample_point_tool() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        // A pair of like buttons, the crosshair in the corner.
        let zoom = ctx.read_response(zoom_button_id()).expect("drawn").rect;
        let button = ctx.read_response(sample_button_id()).expect("drawn").rect;
        assert_eq!(button.size(), zoom.size());
        assert_eq!(button.top(), zoom.top());
        assert!(button.left() > zoom.right());
        let at = button.center();
        for open in [true, false] {
            card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
            card_frame(&ctx, &mut e, vec![press(at, true)]);
            card_frame(&ctx, &mut e, vec![press(at, false)]);
            assert_eq!(e.view.is(Tool::SamplePoints), open);
        }
        assert!(!e.view.vectorscope.zoomed, "no click reached the scope");
        e.toggle_sample_points();
        e.view.sample_points.add([0.5, 0.5]);
        e.toggle_vectorscope();
        assert!(!e.view.is(Tool::SamplePoints));
        assert!(!e.view.sample_points.is_empty());
    }

    /// Hovering a sample point's crosshair lights it, here and on the photo,
    /// until the pointer leaves it.
    #[test]
    fn hovering_a_sample_point_lights_it() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.shown = true;
        e.view.sample_points.add([0.5, 0.5]);
        let recipe = e.document.edit.recipe().clone();
        let frame = crate::rendered::Rendered {
            width: 40,
            height: 30,
            pixels: vec![[0.6, 0.4, 0.3]; 1200],
        };
        e.show_rendered(&frame, recipe);
        card_frame(&ctx, &mut e, vec![]);
        card_frame(&ctx, &mut e, vec![]);
        let at = ctx
            .read_response(sample_marker_id(0))
            .expect("drawn")
            .rect
            .center();
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
        card_frame(&ctx, &mut e, vec![]);
        assert_eq!(e.view.sample_points.scope_hover, Some(0));
        assert!(e.view.sample_points.lit(0));
        card_frame(
            &ctx,
            &mut e,
            vec![egui::Event::PointerMoved(Pos2::new(5., 790.))],
        );
        card_frame(&ctx, &mut e, vec![]);
        assert!(!e.view.sample_points.lit(0));
    }

    /// A sample point's hover gives its Melissa RGB and its hue angle, with how
    /// far it lies from the skin tone line near it; a neutral has no hue.
    #[test]
    fn a_sample_points_values_place_it_against_the_skin_tone_line() {
        let skin = point_values(1, [0.8, 0.6, 0.5]);
        let lines: Vec<&str> = skin.lines().collect();
        assert_eq!(lines[0], "Sample point 1");
        assert!(
            lines[1].starts_with("R ") && lines[1].ends_with('%'),
            "{skin}"
        );
        assert!(
            lines[2].contains("from the skin tone line toward"),
            "{skin}"
        );
        // Toward yellow: the angle is past the line's.
        let yellower = point_values(2, [0.8, 0.7, 0.4]);
        assert!(yellower.ends_with("toward yellow"), "{yellower}");
        let redder = point_values(2, [0.8, 0.45, 0.45]);
        assert!(redder.ends_with("toward red"), "{redder}");
        assert!(
            point_values(3, [0.2, 0.3, 0.8])
                .lines()
                .nth(2)
                .unwrap()
                .ends_with('°')
        );
        assert!(point_values(4, [0.5; 3]).ends_with("Neutral"));
    }

    /// The keyless command opens the sample point tool, showing the scope
    /// first if it is hidden; again, it puts the tool away and leaves the scope.
    #[test]
    fn the_sample_point_command_shows_the_scope_and_opens_the_tool() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        assert!(!e.view.vectorscope.shown);
        e.place_sample_points_command();
        assert!(e.view.vectorscope.shown && e.view.is(Tool::SamplePoints));
        e.place_sample_points_command();
        assert!(e.view.vectorscope.shown && !e.view.is(Tool::SamplePoints));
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
        let image = trace_image(&scope, false);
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
        assert_eq!(trace_image(&scope, true).size, [VECTORSCOPE_CELLS / 2; 2]);
        // An empty scope is clear.
        let empty = trace_image(&Vectorscope::of(&[]), false);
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
                "vectorscope-reference-same",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-reference-zoomed",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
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
            ("vectorscope-sample-points", 330., shown, true),
            ("vectorscope-sample-tool", 330., shown, true),
            ("vectorscope-sample-trail", 330., shown, true),
            ("vectorscope-sample-lit", 330., shown, true),
            (
                "vectorscope-sample-points-zoomed",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-sample-points-smallest",
                330.,
                VectorscopeView {
                    side: MIN_SIDE,
                    ..shown
                },
                true,
            ),
            ("vectorscope-mask", 330., shown, true),
            ("vectorscope-mask-long-name", 300., shown, true),
            ("vectorscope-mask-empty", 330., shown, true),
            (
                "vectorscope-mask-widest",
                330.,
                VectorscopeView { side: 400, ..shown },
                true,
            ),
            (
                "vectorscope-mask-smallest",
                330.,
                VectorscopeView {
                    side: MIN_SIDE,
                    ..shown
                },
                true,
            ),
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
                    if name.starts_with("vectorscope-mask") {
                        select_skin_mask(e, name);
                    }
                    // As the render's frame, of the edit with its mask.
                    let rendered = e.effective_recipe();
                    e.show_rendered(&out, rendered);
                    if name.contains("reference") {
                        // A reference with another white balance and more vibrance: its
                        // trace sits apart from the edit's.
                        // The "same" shot's reference is the edit itself, so its
                        // lines should run along the trace's own edges.
                        let reference = if name == "vectorscope-reference-same" {
                            e.effective_recipe()
                        } else {
                            crate::model::recipe::Recipe {
                                temperature: 4300.,
                                vibrance: 0.3,
                                ..e.effective_recipe()
                            }
                        };
                        e.show_reference(crate::catalog::PhotoId(9), scene(false), reference);
                        let start = std::time::Instant::now();
                        while e.reference_scope.shown(e.reference_scope_due()).is_none() {
                            assert!(start.elapsed().as_secs() < 20, "no reference scope");
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                    if name.starts_with("vectorscope-sample") {
                        // Skin, the sky, foliage and the gray ramp, with the
                        // pointer on the skin's brighter side.
                        for at in [[0.2, 0.5], [0.7, 0.3], [0.7, 0.65], [0.7, 0.9]] {
                            e.view.sample_points.add(at);
                        }
                        let (x, y) = (out.width * 2 / 5, out.height / 2);
                        e.view.readout.shown = Some(out.pixels[(y * out.width + x) as usize]);
                    }
                    if name == "vectorscope-sample-tool" {
                        e.toggle_sample_points();
                    }
                    if name == "vectorscope-sample-lit" {
                        // As the photo's tool finds it under the pointer.
                        e.view.sample_points.photo_hover = Some(0);
                    }
                    if name == "vectorscope-sample-trail" {
                        // Mid-drag from a cooler, more saturated edit: each point's
                        // color then is where its trail starts.
                        let cooler = crate::model::recipe::Recipe {
                            temperature: 4300.,
                            saturation: 0.6,
                            ..e.effective_recipe()
                        };
                        let cooler = cooler.checked().unwrap();
                        let then = crate::develop::render(
                            &image,
                            &cooler,
                            512,
                            rawmakase_cancel::Cancel::NEVER,
                        )
                        .unwrap();
                        let then = crate::develop::quality::reduced(
                            &then,
                            crate::app::develop::vectorscope::EDGE,
                        );
                        let before: Vec<_> = e
                            .view
                            .sample_points
                            .iter()
                            .map(|(slot, at)| {
                                let rgb = crate::app::develop::sample_points::color_at(&then, at);
                                (slot, rgb.unwrap())
                            })
                            .collect();
                        e.view.sample_points.trail_from(&before);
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
                        if name == "vectorscope-sample-trail" {
                            hold_a_slider(e);
                        }
                        let frame = e.begin_edit_frame();
                        e.scope_cards(ui, photo);
                        e.finish_edit_frame(frame, ctx);
                    });
                },
            );
        }
    }

    /// Holds a gesture on Temperature, as a slider dragged and held does, for
    /// the frame drawn next: a shot's frames hold no pointer, so each ends it.
    fn hold_a_slider(e: &mut Editor) {
        let frame = e.document.edit.begin();
        e.document.edit.recipe_mut().temperature += 1.;
        e.document
            .edit
            .finish(frame, crate::edit_session::Gesture::Held);
    }

    /// Gives `e` a mask over the scene's skin, on its left, and selects it in
    /// the Mask tool: named "Skin", or at length for the long-name `shot`, or
    /// with nothing in it for the empty one.
    fn select_skin_mask(e: &mut Editor, shot: &str) {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let components = if shot.ends_with("empty") {
            vec![]
        } else {
            // An ellipse inside the skin's area: left of 45% across, below the
            // strip of hues along the top 12%. Radii are of the long edge.
            vec![MaskComponent::new(MaskShape::Radial {
                center: [0.22, 0.56],
                radii: [0.2, 0.27],
                angle: 0.,
                feather: 0.1,
            })]
        };
        let name = if shot.ends_with("long-name") {
            "Warm light on the left cheek and hand"
        } else {
            "Skin"
        };
        e.document.edit.setup_mut().masks = vec![MaskGroup {
            name: name.into(),
            components,
            ..Default::default()
        }];
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        e.view.masking.selected = Some(0);
    }

    /// Renders the edit shown, as the preview would with the scope shown, and
    /// waits at most twenty seconds for `e`'s scope of it.
    fn measured(e: &mut Editor) {
        let recipe = e.effective_recipe();
        let image = e.document.full().unwrap().clone();
        let out = crate::develop::render(
            &image,
            &recipe.checked().unwrap(),
            crate::app::develop::vectorscope::EDGE,
            rawmakase_cancel::Cancel::NEVER,
        )
        .unwrap();
        e.show_rendered(&out, recipe);
        let start = std::time::Instant::now();
        loop {
            let due = e.vectorscope_due();
            let key = due.as_ref().map(|(k, _)| k.clone());
            if e.vectorscope
                .shown(due)
                .is_some_and(|m| Some(m.key()) == key.as_ref())
            {
                return;
            }
            assert!(start.elapsed().as_secs() < 20, "no vectorscope");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// The mask's name shows in the scope's corner once the scope is of what it
    /// selects, and goes when Selected Mask Only is turned off and the whole
    /// photo's scope arrives.
    #[test]
    fn a_masks_scope_is_labelled_with_its_name() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.shown = true;
        let labelled = |e: &mut Editor| {
            measured(e);
            // Twice: a response is read from the last frame or the one before.
            card_frame(&ctx, e, vec![]);
            card_frame(&ctx, e, vec![]);
            ctx.read_response(mask_label_id()).is_some()
        };
        assert!(!labelled(&mut e), "the whole photo: no label");
        select_skin_mask(&mut e, "vectorscope-mask");
        assert!(labelled(&mut e));
        // Across from the buttons, on their middle.
        let label = ctx.read_response(mask_label_id()).unwrap().rect;
        let zoom = ctx.read_response(zoom_button_id()).unwrap().rect;
        assert!(
            (label.center().y - zoom.center().y).abs() < 0.5,
            "{label:?} {zoom:?}"
        );
        assert!(label.right() < zoom.left());
        e.view.vectorscope.mask_only = false;
        assert!(!labelled(&mut e));
        let _ = e.vectorscope.stop();
    }

    /// Each [`ReferenceLook`] on a reference unlike the edit and on one identical
    /// to it, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): of the
    /// synthetic scene, and of two real photos when
    /// `RAWMAKASE_VECTORSCOPE_PHOTOS` names them (the edit's, then the
    /// reference's, separated by `:`), each at its default settings. A small
    /// render of each real photo is saved beside them.
    #[test]
    fn shots_of_the_reference_looks() {
        use crate::app::develop::vectorscope::VectorscopeView;
        use crate::camera_data::CameraImage;
        use std::sync::Arc;
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS") else {
            return;
        };
        let looks = [
            ("color", ReferenceLook::Color),
            ("outline", ReferenceLook::Outline),
        ];
        let synthetic = scene(false);
        // Each scene: its name, the edit's photo, the reference's, and whether
        // the reference is edited apart (warmer and more vivid).
        let mut scenes: Vec<(&str, Arc<CameraImage>, Arc<CameraImage>, bool)> = vec![
            ("synthetic", synthetic.clone(), synthetic.clone(), true),
            ("synthetic-same", synthetic.clone(), synthetic, false),
        ];
        if let Some(paths) = std::env::var_os("RAWMAKASE_VECTORSCOPE_PHOTOS") {
            let open = |path: &std::path::Path| {
                let raw = crate::photo::open(path, &crate::photo::LensProfiles::none())
                    .expect("the photo opens");
                Arc::new(
                    raw.develop(
                        crate::camera_data::Decode::Half,
                        rawmakase_cancel::Cancel::NEVER,
                    )
                    .expect("the photo develops"),
                )
            };
            let paths: Vec<std::path::PathBuf> = std::env::split_paths(&paths).collect();
            let (ours, theirs) = (open(&paths[0]), open(&paths[1]));
            for (name, image) in [("photo-edit", &ours), ("photo-reference", &theirs)] {
                let recipe = crate::model::recipe::Recipe::default();
                let out = crate::develop::render(
                    image,
                    &recipe.checked().unwrap(),
                    480,
                    rawmakase_cancel::Cancel::NEVER,
                )
                .unwrap();
                image::RgbImage::from_raw(out.width, out.height, out.rgb8())
                    .unwrap()
                    .save(std::path::Path::new(&dir).join(format!("{name}.png")))
                    .unwrap();
            }
            scenes.push(("photos", ours.clone(), theirs, false));
            scenes.push(("photos-same", ours.clone(), ours, false));
        }
        for (scene_name, ours, theirs, apart) in scenes {
            for zoomed in [false, true] {
                for (look_name, look) in looks {
                    let zoom = if zoomed { "-2x" } else { "" };
                    let name = format!("reference-look-{scene_name}{zoom}-{look_name}");
                    let view = VectorscopeView {
                        shown: true,
                        zoomed,
                        reference_look: look,
                        side: 260,
                        ..Default::default()
                    };
                    let (ours, theirs) = (ours.clone(), theirs.clone());
                    crate::app::ui::shots::shot(
                        &name,
                        Vec2::new(300., 560.),
                        move |e, _| {
                            e.module = crate::app::Module::Develop;
                            e.view.vectorscope = view;
                            e.document.metadata = Some(ours.metadata.clone());
                            e.document.set_image(ours.clone());
                            let recipe = e.effective_recipe();
                            let reference = if apart {
                                crate::model::recipe::Recipe {
                                    temperature: 4300.,
                                    vibrance: 0.3,
                                    ..recipe.clone()
                                }
                            } else {
                                recipe.clone()
                            };
                            let out = crate::develop::render(
                                &ours,
                                &recipe.checked().unwrap(),
                                512,
                                rawmakase_cancel::Cancel::NEVER,
                            )
                            .unwrap();
                            e.show_rendered(&out, recipe);
                            e.show_reference(crate::catalog::PhotoId(9), theirs, reference);
                            let start = std::time::Instant::now();
                            while e.reference_scope.shown(e.reference_scope_due()).is_none()
                                || e.vectorscope.shown(e.vectorscope_due()).is_none()
                            {
                                assert!(start.elapsed().as_secs() < 60, "no scopes");
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                        },
                        move |e, ctx| {
                            crate::app::ui::shots::panel(ctx, 280., |ui| {
                                let _side = crate::app::ui::widgets::SectionSide::enter(
                                    ui,
                                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                                );
                                let frame = e.begin_edit_frame();
                                e.scope_cards(ui, true);
                                e.finish_edit_frame(frame, ctx);
                            });
                        },
                    );
                }
            }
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
                    let rendered = e.effective_recipe();
                    e.show_rendered(&out, rendered);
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
                    // Sample points on the skin and the sky, the tool open.
                    e.view.sample_points.add([0.2, 0.5]);
                    e.view.sample_points.add([0.7, 0.3]);
                    e.toggle_sample_points();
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
