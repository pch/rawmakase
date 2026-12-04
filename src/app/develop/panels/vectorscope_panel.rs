//! The vectorscope's card under the histogram: the whole photo's chroma as a
//! trace in the hues it plots, or in Reference View with Show Both Photos
//! in azure, with the reference photo's in orange beside it
//! ([`VectorscopeView::reference_trace`]), on a quiet graticule. The
//! graticule has a plain rim, a short tick of each primary's and secondary's
//! color on it keying its direction, a soft arc where sRGB's limit lies well
//! beyond the rim (green's and magenta's, [`limit_corners`]), a mark at the
//! neutral centre, and the skin tone line in an outlined wedge of the hues and
//! saturations skin looks real in, which names itself when hovered
//! ([`SKIN_TIP`]). While the pointer is over the photo,
//! a ring marks where the pixel under it lands, and crosshairs mark the sample
//! points, the edit's in white and the reference's in orange, the others
//! fading back while one is hovered here or on the photo
//! ([`crate::app::develop::sample_points`]).
//!
//! It has no color bar boxes: a photo is never a test signal, and sRGB output
//! can't break broadcast limits, so they would only be clutter. Its menu shows
//! the skin wedge (the line always shows), zooms to twice the scale, shows the sample points or the
//! reference's trace, or hides the scope. Two buttons in its top right corner zoom and
//! show the sample points, and dragging the card's bottom edge resizes it.
//!
//! While a mask is selected, the trace is of what the mask selects alone, and
//! the mask's name sits in the top left corner, so the scope never changes
//! without saying why. Clicking the name pins the scope to that mask, so it
//! stays on it with other tools and the whole photo's controls.
//!
//! [`VectorscopeView::reference_trace`]: crate::app::develop::vectorscope::VectorscopeView::reference_trace
use crate::app::Editor;
use crate::app::develop::sample_points::{FADED, colors_at, point_name};
use crate::app::develop::state::Tool;
use crate::app::develop::vectorscope::{DEFAULT_SIDE, MIN_SIDE, Measured};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{context_menu, menu_item, menu_separator, menu_width};
use crate::rendered::{CLIP_SECTORS, VECTORSCOPE_CELLS, Vectorscope, chroma, luma};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The skin tone line's angle, in degrees counterclockwise from +Cb. It is the
/// NTSC I axis, which broadcast and grading scopes keep on Rec. 709 scopes: skin of
/// every complexion falls near it, differing in saturation more than in hue.
pub(in crate::app) const SKIN_TONE_DEGREES: f32 = 123.;
/// The zoom button in the scope's corner, by its id, so a test can find it.
pub(in crate::app) fn zoom_button_id() -> egui::Id {
    egui::Id::new("vectorscope-zoom")
}
/// The sample point button beside the zoom button, by its id, so a test can
/// find it.
pub(in crate::app) fn sample_button_id() -> egui::Id {
    egui::Id::new("vectorscope-sample-points")
}
/// The scope's mark for the reference's sample point `index`, or with
/// `false` the edit's, by its id, so a test can find it.
pub(in crate::app) fn sample_mark_id(reference: bool, index: usize) -> egui::Id {
    egui::Id::new(("vectorscope-sample-point", reference, index))
}
/// Sample point `index`'s brightness tick under the histogram, the
/// `reference`'s or the edit's, by its id, so a test can find it.
pub(in crate::app) fn brightness_mark_id(reference: bool, index: usize) -> egui::Id {
    egui::Id::new(("vectorscope-brightness-mark", reference, index))
}
/// The pointer's brightness dot under the histogram, by its id, so a test can
/// find it.
fn pointer_dot_id() -> egui::Id {
    egui::Id::new("vectorscope-pointer-dot")
}
/// The mask's name in the scope's corner, by its id, so a test can find it.
pub(in crate::app) fn mask_label_id() -> egui::Id {
    egui::Id::new("vectorscope-mask")
}
/// The grip along the scope card's bottom edge that resizes the scope.
pub(in crate::app) fn resize_grip_id() -> egui::Id {
    egui::Id::new("vectorscope-resize")
}
/// How far the resize grip reaches above and below the card's bottom edge, in
/// points: into its bottom padding (clear of the scope's bottom ticks) and
/// past the edge where the pill draws.
const GRIP_REACH: (f32, f32) = (space::S, space::M);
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
/// How far an sRGB limit's arc reaches along each edge of the hexagon from
/// its corner, in points.
const LIMIT_CORNER: f32 = 6.;
/// How far beyond the rim, in Cb and Cr, sRGB's limit in a target's direction
/// must lie to be marked: green's and magenta's, about 0.1 out, are; the others,
/// at most 0.013 out, sit on the rim.
const LIMIT_BEYOND: f32 = 0.05;
/// How much of a target's own color its key keeps, the rest a mid gray: enough
/// to name the direction, quiet beside the trace.
const KEY_SATURATION: f32 = 0.55;
/// The skin tone line's color: a warm, light tone that reads on the trace.
const SKIN_LINE: Color32 = Color32::from_rgba_premultiplied(150, 114, 90, 160);
/// The hues of the skin wedge, in degrees counterclockwise from +Cb, the skin
/// tone line ([`SKIN_TONE_DEGREES`]) inside them: the extremes of NIST's
/// reference set of human skin reflectance (Cooksey, Allen and Tsai, J. Res.
/// NIST 122:26, 2017), whose 100 people's inner forearms, lit by D65 and
/// encoded as sRGB, fall from 116° to 136° through the scope's own
/// [`chroma`], half of them from 125° to 131°. A hue holds at any exposure
/// short of clipping. The ColorChecker's skin patches, whose reflectances were
/// matched to measured skin, lie at 122° and 123°. The set has no one darker
/// than L* 43, and forearms are a little less red than faces. Each edge has a
/// degree's margin, as their colors rounded to 8 bits move a fraction of one.
const SKIN_HUES: (f32, f32) = (115., 137.);
/// The saturations of the skin wedge, as Cb–Cr distance from neutral, which,
/// unlike hue, follows exposure. The same 100 people lie from 0.072 to 0.118
/// exposed so that white is white, from 0.040 two stops under, and up to 0.14
/// half a stop over. Inside the wedge's inner edge, skin is gray: very dark
/// skin, or deep shadow, comes nearest it. Past the outer edge it looks
/// painted.
const SKIN_CHROMA: (f32, f32) = (0.02, 0.15);
/// The skin wedge's outline: the skin tone line's warm tone, lighter, so it
/// reads over a face's own orange trace, on a dark edge
/// ([`SKIN_OUTLINE_EDGE`]). A glow behind the trace was tried first and
/// vanished wherever a face was, which is where it is wanted.
const SKIN_OUTLINE: Color32 = Color32::from_rgb(214, 164, 130);
/// The skin wedge's outline while the pointer is inside it: the same warm tone a
/// little lighter, enough to show what the tip is about without outshining
/// the trace.
const SKIN_OUTLINE_HOVERED: Color32 = Color32::from_rgb(234, 192, 162);
/// The dark edge under the skin wedge's outline, keeping it readable on any
/// trace.
const SKIN_OUTLINE_EDGE: Stroke = Stroke {
    width: 3.,
    color: Color32::from_black_alpha(110),
};
/// What the skin wedge is, shown while the pointer is inside it ([`SKIN_HUES`]).
const SKIN_TIP: &str = "Skin tone range (115°–137° around 123°)";
/// The share of the scope's side Cb and Cr from -0.5 to 0.5 take, leaving a
/// margin for the targets at the edge.
const INSET: f32 = 0.94;

/// How many points one unit of Cb or Cr spans in `plot`, the square the scope
/// fills: Cb ±0.5 across nearly all of it ([`INSET`]), or ±0.25 `zoomed`.
fn scale(plot: Rect, zoomed: bool) -> f32 {
    plot.width() * INSET * if zoomed { 2. } else { 1. }
}

/// The chroma `[cb, cr]` at `at` on a scope about `centre`, `scale` points to
/// one unit of Cb or Cr ([`scale`]): Cb rises to the right, Cr upwards.
fn chroma_at(at: Pos2, centre: Pos2, scale: f32) -> [f32; 2] {
    let d = (at - centre) / scale;
    [d.x, -d.y]
}

/// The trace's light in each of `scope`'s cells, 0 to 1, row by row: how many
/// pixels the cell holds, smoothed, on a logarithmic scale up to its busiest
/// cells'. The edit's trace and the reference's are drawn from it alike, so a
/// reference identical to the edit matches it cell for cell.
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
/// `zoomed`: each cell's [`trace_light`] in its hue ([`hue_image`]).
#[cfg(test)]
fn trace_image(scope: &Vectorscope, zoomed: bool) -> egui::ColorImage {
    hue_image(&trace_light(scope), zoomed)
}
/// The trace light `light` as an image the size of the grid, or of its middle
/// half `zoomed`, each cell in the hue where it lies ([`hue_color`]).
/// Premultiplied, so it adds light over the well behind it.
fn hue_image(light: &[f32], zoomed: bool) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let light = light[row * n + col];
            if light <= 0. {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            // The cell's middle: Cb rises to the right, Cr upwards.
            let cb = (col as f32 + 0.5) / n as f32 - 0.5;
            let cr = 0.5 - (row as f32 + 0.5) / n as f32;
            let [r, g, b] = hue_color([cb, cr]).map(|v| v * light);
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
/// The neutral the trace's hues blend to at the centre, and the white the
/// edit's and the reference's traces blend to where they match.
const LIVE_GRAY: f32 = 0.9;
/// The trace's color at chroma `[Cb, Cr]`: the hue there, blending to
/// [`LIVE_GRAY`] towards the centre, where hue means little, so near-neutral
/// colors read as neutral rather than as a vivid fringe.
fn hue_color([cb, cr]: [f32; 2]) -> [f32; 3] {
    let radius = cb.hypot(cr);
    if radius < 1e-6 {
        return [LIVE_GRAY; 3];
    }
    let hue = vivid(cr.atan2(cb));
    let t = (radius / HUE_FULL).min(1.) * HUE_SATURATION;
    hue.map(|v| LIVE_GRAY + (v - LIVE_GRAY) * t)
}
/// The saturation, in Cb and Cr from the centre, at which the trace takes its
/// hue as fully as it does ([`HUE_SATURATION`]).
const HUE_FULL: f32 = 0.12;
/// How much of its hue the trace takes at most, the rest [`LIVE_GRAY`], so its
/// light still shows how many pixels lie there.
const HUE_SATURATION: f32 = 0.85;

/// The edit's trace beside the reference's, with Show Both Photos: a light
/// azure, near white, and opposite the reference's orange, so the two blend to
/// white. About as bright as [`REFERENCE_INK`] (a Rec. 709 luminance of 0.77
/// to its 0.72), so neither photo outshines the other.
const LIVE_AZURE: [f32; 3] = [0.56, 0.81, 1.];

/// The edit's trace light `live` and the reference's `reference` as an image the
/// size of the grid or of its middle half `zoomed`.
/// Each cell is as bright as the stronger photo's light there. Its color goes
/// from [`LIVE_AZURE`] where only the edit holds colors, through
/// [`LIVE_GRAY`] where both hold as much, to [`REFERENCE_INK`] where only the
/// reference does, by how far apart their lights are. Premultiplied, as
/// [`hue_image`] is.
fn color_image(live: &[f32], reference: &[f32], zoomed: bool) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let i = row * n + col;
            let (l, r) = (live[i], reference[i]);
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
/// The reference's color, its trace's and its sample point's: a light orange,
/// opposite the edit's azure, so the two blend to white where they match.
const REFERENCE_INK: [f32; 3] = [1., 0.68, 0.34];

/// `cells`, an `n`-square grid, averaged over 3 × 3 cells. At the grid's edge
/// and corners the average is over the cells that exist, so the rim, where the
/// most saturated colors land, isn't dimmed.
fn box_blur(cells: &[f32], n: usize) -> Vec<f32> {
    let mut out = vec![0.; n * n];
    for row in 0..n {
        for col in 0..n {
            let rows = row.saturating_sub(1)..=(row + 1).min(n - 1);
            let cols = col.saturating_sub(1)..=(col + 1).min(n - 1);
            let count = (rows.clone().count() * cols.clone().count()) as f32;
            let mut sum = 0.;
            for r in rows {
                for c in cols.clone() {
                    sum += cells[r * n + c];
                }
            }
            out[row * n + col] = sum / count;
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

/// The edit's trace light `live` as drawn: in its hues ([`hue_image`]), or,
/// with the `reference`'s light to show beside it, in azure blended with the
/// reference's orange ([`color_image`]). The hues stay until a reference
/// shows, so Show Both Photos changes nothing without one.
fn drawn_image(live: &[f32], reference: Option<&[f32]>, zoomed: bool) -> egui::ColorImage {
    match reference {
        Some(reference) => color_image(live, reference, zoomed),
        None => hue_image(live, zoomed),
    }
}

/// The trace drawn ([`drawn_image`]): the edit's trace light `live`, of
/// measurement `attempt`, beside the `reference`'s light if it shows, with the
/// reference's measurement.
fn trace_texture(
    ctx: &egui::Context,
    attempt: u64,
    live: &[f32],
    reference: Option<(&Measured, &std::sync::Arc<[f32]>)>,
    zoomed: bool,
) -> egui::TextureHandle {
    // Each scope's attempt is its own count, so the reference's is kept apart.
    let made = (attempt, reference.map(|(m, _)| m.attempt()), zoomed);
    cached_texture(ctx, "vectorscope", made, || {
        drawn_image(live, reference.map(|(_, r)| &r[..]), zoomed)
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

/// Whether a chroma `[cb, cr]` lies inside the skin wedge ([`SKIN_HUES`],
/// [`SKIN_CHROMA`]).
fn in_skin_wedge([cb, cr]: [f32; 2]) -> bool {
    let ((from, to), (inner, outer)) = (SKIN_HUES, SKIN_CHROMA);
    let degrees = cr.atan2(cb).to_degrees();
    (from..=to).contains(&degrees) && (inner..=outer).contains(&cb.hypot(cr))
}
/// The skin wedge's outline ([`SKIN_HUES`], [`SKIN_CHROMA`]) about `centre`,
/// `scale` points to one unit of Cb or Cr.
fn skin_outline(centre: Pos2, scale: f32) -> Vec<Pos2> {
    const STEPS: usize = 16;
    let ((from, to), (inner, outer)) = (SKIN_HUES, SKIN_CHROMA);
    let at = |k: usize, chroma: f32| {
        let angle = (from + (to - from) * k as f32 / STEPS as f32).to_radians();
        centre + Vec2::new(angle.cos(), -angle.sin()) * chroma * scale
    };
    (0..=STEPS)
        .map(|k| at(k, outer))
        .chain((0..=STEPS).rev().map(|k| at(k, inner)))
        .collect()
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
/// A sample point's mark on the scope, on a dark edge so it reads on any
/// trace and never as the pointer's ring: the edit's an upright white cross,
/// the `reference`'s a diagonal orange one, told apart by their shape where
/// the reference's sits on its own orange trace or an orange stretch of the
/// edit's.
fn sample_mark(painter: &egui::Painter, at: Pos2, reference: bool) {
    let (ink, dark) = sample_inks(reference);
    let axes = if reference {
        let d = std::f32::consts::FRAC_1_SQRT_2;
        [Vec2::new(d, d), Vec2::new(d, -d)]
    } else {
        [Vec2::X, Vec2::Y]
    };
    for (width, ink) in [(3.5, dark), (1.5, ink)] {
        for axis in axes {
            painter.line_segment(
                [at - axis * POINT_ARM, at + axis * POINT_ARM],
                Stroke::new(width, ink),
            );
        }
    }
}
/// A sample point's mark's ink and its dark edge: white for the edit's,
/// orange for the `reference`'s.
fn sample_inks(reference: bool) -> (Color32, Color32) {
    let ink = if reference {
        color(REFERENCE_INK, 1.)
    } else {
        Color32::from_white_alpha(245)
    };
    (ink, Color32::from_black_alpha(160))
}
/// Which of the edit's and the reference's sample points, by index, are
/// compared with each other, given how many each photo has: where one photo
/// has a single point, it with each of the other's; where both have several,
/// none, as which goes with which is not known.
fn pairs(edit: usize, reference: usize) -> Vec<(usize, usize)> {
    match (edit, reference) {
        (1, _) => (0..reference).map(|r| (0, r)).collect(),
        (_, 1) => (0..edit).map(|e| (e, 0)).collect(),
        _ => Vec::new(),
    }
}
/// How far a sample point's cross reaches either side of its color, in points.
const POINT_ARM: f32 = 5.;

/// Where the pointer's color is marked on the scope.
#[derive(Debug, PartialEq)]
enum PointerMark {
    /// On the scope, where the color plots: a ring.
    At(Pos2),
    /// Off the scope, which zoomed a vivid color reaches: an arrowhead with
    /// its tip `at` the scope's edge, pointing `outward` (a unit vector) toward
    /// where the color lies.
    Beyond { at: Pos2, outward: Vec2 },
}

/// Whether a color plotted `at` falls off the scope drawn in `plot`, that is,
/// within `margin` points of the plot's edge or beyond it. If so, returns
/// where the line from the centre toward the color crosses that margin, and
/// the line's direction (a unit vector); `None` if the color shows.
fn off_scope(plot: Rect, at: Pos2, margin: f32) -> Option<(Pos2, Vec2)> {
    let shown = plot.shrink(margin);
    if shown.contains(at) {
        return None;
    }
    let centre = plot.center();
    let off = at - centre;
    let half = shown.size() / 2.;
    // How far along `off` the line leaves the shown square.
    let reach = (half.x / off.x.abs()).min(half.y / off.y.abs());
    Some((centre + off * reach, off.normalized()))
}

/// The [`PointerMark`] for a color plotted `at` on the scope drawn in `plot`:
/// a ring wherever it can be seen whole, beyond the rim included, else an
/// arrowhead at the plot's edge on the line from the centre toward it.
fn pointer_mark(plot: Rect, at: Pos2) -> PointerMark {
    // Room for the ring, and its dark edge, inside the plot.
    match off_scope(plot, at, 4.) {
        None => PointerMark::At(at),
        Some((at, outward)) => PointerMark::Beyond { at, outward },
    }
}

/// Where a sample point's cross goes for a color plotted `at` on the scope
/// drawn in `plot`, and, off the scope, the direction toward the color, for
/// an arrowhead between the cross and the plot's edge. Off the scope, the
/// cross stays whole inside the plot, on the line toward the color.
fn sample_cross(plot: Rect, at: Pos2) -> (Pos2, Option<Vec2>) {
    // Room for the cross's arms, and their dark edge, inside the plot, so a
    // cross too near the edge to show whole is moved in as one beyond it is.
    match off_scope(plot, at, POINT_ARM + 2.) {
        None => (at, None),
        Some((edge, outward)) => (
            edge - outward * (SAMPLE_ARROW + 1. + POINT_ARM),
            Some(outward),
        ),
    }
}

/// An arrowhead `length` long and as wide, its tip `at`, pointing `outward`
/// (a unit vector), in `ink` on an `edge`.
fn arrowhead(
    painter: &egui::Painter,
    at: Pos2,
    outward: Vec2,
    length: f32,
    (ink, edge): (Color32, Color32),
) {
    let across = outward.rot90() * length / 2.;
    let base = at - outward * length;
    let head = vec![at, base + across, base - across];
    painter.add(egui::Shape::convex_polygon(
        head,
        ink,
        Stroke::new(1., edge),
    ));
}

/// The pointer's [`PointerMark`] in `ink`, on a dark edge so it reads on any
/// trace.
fn draw_pointer_mark(painter: &egui::Painter, mark: PointerMark, ink: Color32) {
    let edge = Color32::from_black_alpha(90);
    match mark {
        PointerMark::At(at) => {
            painter.circle_stroke(at, 3., Stroke::new(2., edge));
            painter.circle_stroke(at, 3., Stroke::new(1., ink));
        }
        PointerMark::Beyond { at, outward } => {
            arrowhead(painter, at, outward, POINTER_ARROW, (ink, edge));
        }
    }
}
/// The length and width of the pointer's arrowhead at the scope's edge, in
/// points.
const POINTER_ARROW: f32 = 10.;
/// The length and width of the arrowhead beside a sample point's cross when
/// its color lies off the scope, in points.
const SAMPLE_ARROW: f32 = 7.;

/// What a sample point's hover reads: its Melissa RGB percentages, as the
/// readout under the histogram reads the pointer's; its brightness, the scope's
/// own luma as a percentage; its hue angle on the scope (`None` for a neutral);
/// its saturation, how far out it sits as a percentage of the way to the rim;
/// and how far its hue lies from the skin tone line when within [`SKIN_NEAR`]
/// of it, in degrees, more toward yellow.
///
/// Brightness and saturation are read as the scope places the point, so two
/// points of one paint at different brightness sit at different distances
/// out: matching brightness first makes their saturation comparable.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reading {
    melissa: [f32; 3],
    brightness: f32,
    hue: Option<f32>,
    saturation: f32,
    skin: Option<f32>,
}
impl Reading {
    fn of(rgb: [f32; 3]) -> Self {
        let [cb, cr] = chroma(rgb);
        let hue =
            (cb.hypot(cr) >= NEUTRAL_CHROMA).then(|| cr.atan2(cb).to_degrees().rem_euclid(360.));
        let skin = hue
            .map(|angle| signed_degrees(angle - SKIN_TONE_DEGREES))
            .filter(|off| off.abs() <= SKIN_NEAR);
        Self {
            melissa: crate::app::develop::readout::melissa_percent(rgb),
            brightness: luma(rgb) * 100.,
            hue,
            // The rim is a Cb or Cr of 0.5.
            saturation: cb.hypot(cr) / 0.5 * 100.,
            skin,
        }
    }
}
/// An angle in degrees as the nearer way round: from -180 to 180.
fn signed_degrees(angle: f32) -> f32 {
    (angle + 180.).rem_euclid(360.) - 180.
}

/// How one sample point's [`Reading`] differs from the other's: how much
/// brighter and more saturated, in percentage points, and how far round its
/// hue lies, in degrees, counterclockwise above zero (`None` beside a neutral).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Comparison {
    brightness: f32,
    hue: Option<f32>,
    saturation: f32,
    /// The hue the point lies toward from the other's.
    toward: &'static str,
}
impl Comparison {
    fn of(this: Reading, other: Reading) -> Self {
        let hue = this
            .hue
            .zip(other.hue)
            .map(|(a, b)| (b, signed_degrees(a - b)));
        Self {
            brightness: this.brightness - other.brightness,
            hue: hue.map(|(_, d)| d),
            saturation: this.saturation - other.saturation,
            toward: hue.map_or("", |(from, d)| hue_toward(from + d / 2., d > 0.)),
        }
    }
    /// The differences for the hover's Brightness, Hue and Saturation
    /// columns, whose headings name what each is of: signed percentage points
    /// ("+0.4 %", "−6.0 %"), the hue as degrees toward the primary or
    /// secondary it lies toward ("24° toward yellow", as the skin tone line's
    /// row puts it), "Same", and "—" for hue beside a neutral, which has none.
    fn columns(&self) -> [String; 3] {
        let percent = |d: f32| {
            if (d * 10.).round() == 0. {
                "Same".to_owned()
            } else {
                // A true minus, as wide as the plus, rather than a hyphen.
                let sign = if d > 0. { '+' } else { '\u{2212}' };
                format!("{sign}{:.1} %", d.abs())
            }
        };
        let hue = match self.hue {
            None => "—".to_owned(),
            Some(d) if d.round() == 0. => "Same".to_owned(),
            Some(d) => format!("{:.0}° toward {}", d.abs(), self.toward),
        };
        [percent(self.brightness), hue, percent(self.saturation)]
    }
}
/// The primary or secondary first met going round the scope from hue `from`
/// (degrees), counterclockwise when `up`: where a hue moving that way is headed.
fn hue_toward(from: f32, up: bool) -> &'static str {
    const NAMED: [(&str, [f32; 3]); 6] = [
        ("red", [1., 0., 0.]),
        ("yellow", [1., 1., 0.]),
        ("green", [0., 1., 0.]),
        ("cyan", [0., 1., 1.]),
        ("blue", [0., 0., 1.]),
        ("magenta", [1., 0., 1.]),
    ];
    let ahead = |rgb: [f32; 3]| {
        let [cb, cr] = chroma(rgb);
        let gap = (cr.atan2(cb).to_degrees() - from).rem_euclid(360.);
        let gap = if up { gap } else { 360. - gap };
        gap.rem_euclid(360.)
    };
    NAMED
        .into_iter()
        .min_by(|a, b| ahead(a.1).total_cmp(&ahead(b.1)))
        .map_or("", |(name, _)| name)
}
/// The chroma below which a sample point is called neutral rather than given
/// a hue: about a hundredth of the way from the centre to a primary.
const NEUTRAL_CHROMA: f32 = 0.005;
/// How near the skin tone line, in degrees, a hue is read against it.
const SKIN_NEAR: f32 = 45.;
/// The side of the color swatch in a sample point's hover, in points.
const SWATCH: f32 = 32.;

/// A sample point's hover. A swatch of its color (encoded sRGB, `rgb`) heads
/// it, beside `title` and its Melissa RGB on one line, as the readout under
/// the histogram writes them. Its [`Reading`] follows in three columns,
/// Brightness, Hue and Saturation, in the order they are best matched. With
/// the `other` point placed (its name and color), how this one differs from
/// it ([`Comparison`]) sits under each value; alone, a last line says how far
/// it lies from the skin tone line, when it is near it.
fn sample_reading_ui(
    ui: &mut egui::Ui,
    title: &str,
    rgb: [f32; 3],
    other: Option<(&str, [f32; 3])>,
) {
    let palette = theme::palette(ui.ctx());
    let reading = Reading::of(rgb);
    let small = |t: String, tone| {
        egui::RichText::new(t)
            .size(text::SMALL)
            .color(palette.tone(tone))
    };
    ui.spacing_mut().item_spacing = Vec2::new(space::M, space::XXS);
    ui.horizontal(|ui| {
        let (swatch, _) = ui.allocate_exact_size(Vec2::splat(SWATCH), Sense::hover());
        ui.painter()
            .rect_filled(swatch, radius::CONTROL, color(rgb, 1.));
        ui.painter().rect_stroke(
            swatch,
            radius::CONTROL,
            Stroke::new(1., palette.tone(Tone::OUTLINE)),
            egui::StrokeKind::Inside,
        );
        ui.vertical(|ui| {
            ui.label(small(title.to_owned(), Tone::STRONG));
            let rgb = crate::app::develop::readout::text(reading.melissa);
            ui.label(small(rgb, Tone::MUTED));
        });
    });
    ui.add_space(space::S);

    let labels = ["Brightness", "Hue", "Saturation"].map(str::to_owned);
    let values = [
        format!("{:.1} %", reading.brightness),
        reading.hue.map_or("Neutral".into(), |h| format!("{h:.0}°")),
        format!("{:.1} %", reading.saturation),
    ];
    let compared = other.map(|(name, rgb)| {
        let words = Comparison::of(reading, Reading::of(rgb)).columns();
        (format!("Compared with {name}"), words)
    });
    // Each column as wide as its widest line, so a difference sits under the
    // value it is of.
    let font = egui::FontId::proportional(text::SMALL);
    let width = |t: &str| {
        ui.fonts_mut(|f| f.layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE))
            .size()
            .x
    };
    let widths: [f32; 3] = std::array::from_fn(|i| {
        let mut w = width(&labels[i]).max(width(&values[i]));
        if let Some((_, words)) = &compared {
            w = w.max(width(&words[i]));
        }
        w
    });
    let height = ui.fonts_mut(|f| f.row_height(&font));
    let line = |ui: &mut egui::Ui, texts: &[String; 3], tone| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::L;
            for (t, w) in texts.iter().zip(widths) {
                let left = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(Vec2::new(w, height), left, |ui| {
                    // The whole column's width, which a label alone would
                    // shrink to its own text.
                    ui.set_min_width(w);
                    ui.label(small(t.clone(), tone));
                });
            }
        });
    };
    line(ui, &labels, Tone::MUTED);
    line(ui, &values, Tone::STRONG);
    if let Some((heading, words)) = &compared {
        ui.add_space(space::S);
        ui.label(small(heading.clone(), Tone::MUTED));
        line(ui, words, Tone::STRONG);
    } else if let Some(off) = reading.skin {
        let value = if off.abs() < 0.5 {
            "On the line".to_owned()
        } else {
            let way = if off > 0. { "yellow" } else { "red" };
            format!("{:.0}° toward {way}", off.abs())
        };
        ui.add_space(space::S);
        ui.horizontal(|ui| {
            ui.label(small("Skin tone line".to_owned(), Tone::MUTED));
            ui.label(small(value, Tone::STRONG));
        });
    }
}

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

/// The corners of the hexagon sRGB's primaries and secondaries span where it
/// lies [`LIMIT_BEYOND`] the rim, each with the corners either side of it:
/// `[before, corner, after]`, as chroma. No color in a corner's direction
/// reaches beyond it, as the hexagon is all of sRGB's gamut, flattened.
fn limit_corners() -> Vec<[[f32; 2]; 3]> {
    let corners = TARGETS.map(chroma);
    (0..corners.len())
        .filter(|&i| corners[i][0].hypot(corners[i][1]) > 0.5 + LIMIT_BEYOND)
        .map(|i| {
            let n = corners.len();
            [corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]]
        })
        .collect()
}

/// How brightly the rim lights for a sector where `share` of the photo's pixels
/// clip, from 0 to 1 on a logarithmic scale ([`CLIP_SHOWN`]); `None` below it.
fn clip_light(share: f32) -> Option<f32> {
    let (from, full) = CLIP_SHOWN;
    (share >= from).then(|| ((share / from).ln() / (full / from).ln()).clamp(0., 1.))
}

/// The colors the scope marked in a frame: the sample points' (the edit's
/// then the reference's, each in order, while the points show) and the
/// pointer's, so the histogram can tick their brightness from the same
/// measurement.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Marks {
    points: [Vec<[f32; 3]>; 2],
    /// Whether each point's tick is faded back, as `points`, as its ring on
    /// the photo is ([`SamplePoints::faded`]).
    ///
    /// [`SamplePoints::faded`]: crate::app::develop::sample_points::SamplePoints::faded
    faded: [Vec<bool>; 2],
    pointer: Option<[f32; 3]>,
}

/// How tall a sample point's brightness tick under the histogram is, in points.
const TICK: f32 = 4.;

/// The sample points' brightness under the histogram's bars at `axis`, the
/// one axis the scope can't show: two points whose hue and saturation are to
/// be matched can be brought to one brightness first, which is what makes
/// their distances out comparable. The histogram's axis is the same encoded
/// 0–100 % the scope reads, so a tick sits under the tones its color has.
/// Drawn as quietly as the scope's rim, a helper rather than a second scope: a
/// short tick hanging under the well at each point's brightness, white for the
/// edit's and orange for the reference's as their crosses on the scope, and a
/// faint dot for the color under the pointer. The ticks show only while the
/// points do and one is placed; the dot shows whenever the pointer is over the
/// photo, as it is as quiet as the rim. Hovering a tick gives the values.
pub(in crate::app) fn brightness_ticks(ui: &egui::Ui, axis: Rect, marks: Marks) {
    let Marks {
        points,
        faded,
        pointer,
    } = marks;
    let palette = theme::palette(ui.ctx());
    let painter = ui.painter();
    let x = |rgb: [f32; 3]| axis.left() + axis.width() * Reading::of(rgb).brightness / 100.;
    // Hung from the bars' baseline, so a tick reads as a mark on its axis.
    let top = axis.bottom() + 1.;
    let bottom = top + TICK;
    // The reference's first, so the edit's, which move, draw over them, and
    // the focused last of all.
    let mut ticks: Vec<_> = [(true, &points[1]), (false, &points[0])]
        .into_iter()
        .flat_map(|(reference, rgb)| {
            rgb.iter()
                .enumerate()
                .map(move |(i, &rgb)| (reference, i, rgb))
        })
        .collect();
    let faded = |reference: bool, index: usize| {
        faded[usize::from(reference)]
            .get(index)
            .copied()
            .unwrap_or(false)
    };
    ticks.sort_by_key(|&(reference, index, _)| !faded(reference, index));
    // Ticks close together are all hovered at once; one tip, the topmost's,
    // is enough, as each tells every point's brightness.
    let mut hovered = None;
    for (reference, index, rgb) in ticks {
        let at = x(rgb);
        let ink = if reference {
            color(REFERENCE_INK, 1.)
        } else {
            Color32::from_white_alpha(230)
        };
        let strength = if faded(reference, index) { FADED } else { 1. };
        painter.line_segment(
            [Pos2::new(at, top), Pos2::new(at, bottom)],
            Stroke::new(1.5, ink.gamma_multiply(strength)),
        );
        let reach = Rect::from_x_y_ranges((at - space::XS)..=(at + space::XS), top..=bottom);
        let response = ui.interact(reach, brightness_mark_id(reference, index), Sense::hover());
        let count = points[usize::from(reference)].len();
        let name = format!("{} brightness", point_name(reference, index, count));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &name));
        if response.hovered() {
            hovered = Some(response);
        }
    }
    // Over the ticks, as on the scope.
    if let Some(rgb) = pointer {
        let dot = palette.tone(Tone::BRIGHT).gamma_multiply(0.5);
        let at = Pos2::new(x(rgb), (top + bottom) / 2.);
        painter.circle_filled(at, 1.5, dot);
        ui.interact(
            Rect::from_center_size(at, Vec2::splat(3.)),
            pointer_dot_id(),
            Sense::hover(),
        );
    }
    if let Some(response) = hovered {
        response.on_hover_ui(|ui| brightness_tip_ui(ui, &points));
    }
}

/// A brightness tick's hover: what it is, then each sample point's
/// brightness and, with one on each photo, how far apart they are.
fn brightness_tip_ui(ui: &mut egui::Ui, [edit, reference]: &[Vec<[f32; 3]>; 2]) {
    let palette = theme::palette(ui.ctx());
    let small = |t: String, tone| {
        egui::RichText::new(t)
            .size(text::SMALL)
            .color(palette.tone(tone))
    };
    ui.spacing_mut().item_spacing = Vec2::new(space::M, space::XXS);
    ui.label(small("Brightness".into(), Tone::STRONG));
    // Each photo's from darkest to brightest, as the histogram's axis runs,
    // named on its first row only: the points aren't numbered.
    let rows: Vec<(&str, String)> = [("Sample", edit), ("Reference", reference)]
        .into_iter()
        .flat_map(|(name, colors)| {
            let mut values: Vec<f32> = colors.iter().map(|&c| Reading::of(c).brightness).collect();
            values.sort_by(f32::total_cmp);
            values
                .into_iter()
                .enumerate()
                .map(move |(i, v)| (if i == 0 { name } else { "" }, format!("{v:.1} %")))
        })
        .collect();
    egui::Grid::new("brightness-tip")
        .num_columns(2)
        .spacing(Vec2::new(space::L, space::XXS))
        .show(ui, |ui| {
            for (name, value) in rows {
                ui.label(small(name.to_owned(), Tone::MUTED));
                ui.label(small(value, Tone::STRONG));
                ui.end_row();
            }
        });
    if let ([edit], [reference]) = (&edit[..], &reference[..]) {
        let d = Comparison::of(Reading::of(*edit), Reading::of(*reference)).brightness;
        let text = if (d * 10.).round() == 0. {
            "Matched: hue and saturation compare fairly".to_owned()
        } else {
            let way = if d > 0. { "brighter" } else { "darker" };
            format!("Sample is {:.1} % {way}", d.abs())
        };
        ui.add_space(space::XXS);
        ui.label(small(text, Tone::MUTED));
    }
}

/// The height the card leaves below it for the panels that scroll there, so
/// a large scope in a short window still leaves a few of their rows in view.
/// It counts from the scope's bottom, so it includes the card's own padding.
const ROOM_BELOW: f32 = 6. * crate::app::ui::design::size::HEADER;

impl Editor {
    /// The vectorscope: the trace of the shown edit's whole photo on its
    /// graticule, square, at the side the user chose, or smaller if the panel
    /// is narrower or the window too short to keep [`ROOM_BELOW`] for the
    /// panels under the card. A right-click opens its menu. Returns the side
    /// drawn and the largest it could be, for [`Self::vectorscope_resize_grip`],
    /// and the colors it marked, for [`brightness_ticks`].
    pub(in crate::app) fn vectorscope_ui(&mut self, ui: &mut egui::Ui) -> (f32, f32, Marks) {
        let palette = theme::palette(ui.ctx());
        // From the panel's own bottom edge, its clip, rather than the height
        // available, which in an area that sizes to its contents is only what
        // they took last frame.
        let below = ui.clip_rect().bottom() - ui.cursor().top();
        let tallest = (below - ROOM_BELOW).max(f32::from(MIN_SIDE));
        let widest = ui.available_width().min(tallest);
        let side = f32::from(self.view.vectorscope.side).min(widest);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), side), Sense::hover());
        let plot = Rect::from_center_size(row.center(), Vec2::splat(side));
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
        // Where sRGB's limit lies well beyond the rim, a soft arc rounds that
        // corner of the hexagon its primaries and secondaries span, so a trained
        // eye can judge how far each hue can go; elsewhere the rim is near enough.
        // Zoomed, the corners are off the scope.
        if !view.zoomed {
            let stroke = Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG).gamma_multiply(0.6));
            for [before, at, after] in limit_corners() {
                let towards = |next: [f32; 2]| {
                    point(at) + (point(next) - point(at)).normalized() * LIMIT_CORNER
                };
                painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                    [towards(before), point(at), towards(after)],
                    false,
                    Color32::TRANSPARENT,
                    stroke,
                ));
            }
        }

        let due = self.vectorscope_due();
        let due_mask = self.scope_mask();
        let reference = self.reference_scope_due();
        let ctx = ui.ctx().clone();
        // Each scope asked for once, its trace light made once per measurement:
        // the trace, the clipping gauge, the mask's state and the sample point
        // all come from the one measurement taken.
        let edit = self.core.vectorscope.trace(due, |scope| {
            std::sync::Arc::<[f32]>::from(trace_light(scope))
        });
        let reference = self.core.reference_scope.trace(reference, |scope| {
            std::sync::Arc::<[f32]>::from(trace_light(scope))
        });
        let clipped = edit.map(|(m, _)| m.clipped());
        // Each sample point's color, from the frame its photo's trace is of. The
        // edit's hides while Crop shows the photo uncropped, where it doesn't sit.
        let points = &self.view.sample_points;
        let on = points.on();
        let edit_rgb = match edit {
            Some((m, _)) if !self.view.is(Tool::Crop) => colors_at(m.pixels(), points.edit()),
            _ => Vec::new(),
        };
        let trace = edit.map(|(m, light)| {
            let reference = reference.filter(|_| view.reference_trace);
            trace_texture(&ctx, m.attempt(), light, reference, view.zoomed)
        });
        // With a mask: which one, and whether it selects anything. It is named
        // by its place in the edit's masks, the one the scope is due for: a
        // scope kept while a frame of a changed mask list is awaited was
        // measured at its index in the old list ([`Editor::vectorscope_due`]).
        let isolated = edit.and_then(|(m, _)| {
            m.mask()?;
            Some((due_mask?, m.scope().weight() >= 1.))
        });
        let reference_rgb = reference.map_or_else(Vec::new, |(m, _)| {
            colors_at(m.pixels(), points.reference(self.reference.photo))
        });
        // Each image spans Cb ±0.5, or its middle half zoomed: the same size.
        let shown = Rect::from_center_size(centre, Vec2::splat(plot.width() * INSET));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        if let Some(texture) = &trace {
            painter.image(texture.id(), shown, uv, Color32::WHITE);
        }
        if let Some((_, false)) = isolated {
            let galley = painter.layout(
                "This mask selects nothing".into(),
                egui::FontId::proportional(text::SMALL),
                palette.tone(Tone::MUTED),
                rim * 1.6,
            );
            let at = centre - galley.size() / 2. + Vec2::new(0., rim * 0.35);
            painter.galley(at, galley, Color32::PLACEHOLDER);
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
        // The skin wedge's outline over the trace, where a face's cloud would
        // hide anything drawn under it, with the skin tone line through it.
        // Hovered, it lightens a little, naming what the tip that shows is
        // about.
        let on_skin = view.skin_wedge
            && response
                .hover_pos()
                .is_some_and(|at| in_skin_wedge(chroma_at(at, centre, scale)));
        if view.skin_wedge {
            let outline = skin_outline(centre, scale);
            let stroke = if on_skin {
                Stroke::new(1.25, SKIN_OUTLINE_HOVERED)
            } else {
                Stroke::new(1., SKIN_OUTLINE)
            };
            painter.add(egui::Shape::closed_line(outline.clone(), SKIN_OUTLINE_EDGE));
            painter.add(egui::Shape::closed_line(outline, stroke));
        }
        // The skin tone line is quiet enough to stay; only the wedge hides.
        let angle = SKIN_TONE_DEGREES.to_radians();
        let end = centre + Vec2::new(angle.cos(), -angle.sin()) * rim;
        painter.line_segment([centre, end], Stroke::new(1., SKIN_LINE));
        // Where the pixels under the pointer land, read from the trace's own
        // frame as a sample point there would read them. Zoomed, a vivid color
        // can lie off the scope, and is marked at its edge pointing out rather
        // than lost; the zoom stays, as the pointer may be passing over it.
        let pointer_rgb = edit.and_then(|(m, _)| self.view.readout.marked(m.pixels()));
        let colors = [edit_rgb, reference_rgb];
        let hovered = self.sample_marks(ui, &painter, plot, point, &colors);
        // Drawn over the sample points, as the pointer may be finding which
        // point is which.
        if let Some(rgb) = pointer_rgb {
            let mark = pointer_mark(plot, point(chroma(rgb)));
            let ink = palette.tone(Tone::BRIGHT).gamma_multiply(0.85);
            draw_pointer_mark(&painter, mark, ink);
        }
        if self.view.sample_points.hover_in_scope(hovered) {
            // The crosses were drawn with the focus before; draw them again,
            // as the pointer may have come to rest.
            ui.ctx().request_repaint();
        }
        let response = if hovered.is_some() {
            response
        } else if on_skin {
            response.on_hover_text(SKIN_TIP)
        } else {
            response.on_hover_text(
                "Vectorscope (Rec. 709) · Double-click to zoom 2× · Right-click for options",
            )
        };
        // Drawn after the scope's own area, so its clicks stay the buttons'.
        self.vectorscope_buttons(ui, row);
        if let Some((mask, ..)) = isolated {
            let reach = rim + 1. + KEY_LENGTH;
            self.vectorscope_mask_label(ui, row, mask, (centre, reach));
        }

        context_menu(&response, |ui| self.vectorscope_menu(ui));
        if response.double_clicked() {
            self.view.vectorscope.zoomed = !self.view.vectorscope.zoomed;
        }
        let marks = Marks {
            faded: std::array::from_fn(|side| {
                (0..colors[side].len())
                    .map(|i| self.view.sample_points.faded(side == 1, i))
                    .collect()
            }),
            points: colors.map(|c| if on { c } else { Vec::new() }),
            pointer: pointer_rgb,
        };
        (side, widest, marks)
    }

    /// The vectorscope's right-click menu.
    fn vectorscope_menu(&mut self, ui: &mut egui::Ui) {
        menu_width(ui, 200.);
        ui.spacing_mut().item_spacing.y = 0.;
        let view = &mut self.view.vectorscope;
        if menu_item(ui, "Skin Tone Wedge", "", true, view.skin_wedge) {
            view.skin_wedge = !view.skin_wedge;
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
        let on = self.view.sample_points.on();
        if menu_item(ui, "Sample Points", "", true, on) {
            self.toggle_sample_points();
            ui.close();
        }
        menu_separator(ui);
        // Only Reference View has a reference to trace: elsewhere the item
        // says so, rather than leaving its reason to a hover.
        let reference_view = self.reference_view();
        let label = if reference_view {
            "Show Both Photos"
        } else {
            "Show Both Photos (in Reference View)"
        };
        let view = &mut self.view.vectorscope;
        if menu_item(ui, label, "", reference_view, view.reference_trace) {
            view.reference_trace = !view.reference_trace;
            ui.close();
        }
        menu_separator(ui);
        self.scope_menu_items(ui);
    }

    /// The sample points' crosshairs where their colors land, `colors`, the
    /// edit's then the reference's. The one hovered here or on the photo is
    /// drawn over the rest. Where one photo
    /// has a single point and the other has points too, a dashed line joins it
    /// to each of them ([`pairs`]), so how far the edit's are from matching
    /// shows. Hovering one gives its values. Returns the one hovered, by photo
    /// (the reference's when `true`) and index, whose hover then replaces the
    /// scope's.
    fn sample_marks(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        plot: Rect,
        point: impl Fn([f32; 2]) -> Pos2,
        colors: &[Vec<[f32; 3]>; 2],
    ) -> Option<(bool, usize)> {
        // Each cross where its color plots, or, off the scope, inside it with
        // an arrowhead toward the color.
        let crosses = colors.each_ref().map(|colors| {
            colors
                .iter()
                .map(|&rgb| sample_cross(plot, point(chroma(rgb))))
                .collect::<Vec<_>>()
        });
        let points = &self.view.sample_points;
        let focused = |reference: bool, index: usize| points.focused(reference, index);
        let [edit, reference] = &crosses;
        for (e, r) in pairs(edit.len(), reference.len()) {
            let line = [edit[e].0, reference[r].0];
            if line[0].distance(line[1]) > 2. * POINT_ARM {
                let stroke = Stroke::new(1., Color32::from_white_alpha(110));
                painter.extend(egui::Shape::dashed_line(&line, stroke, 3., 3.));
            }
        }
        // Overlapping crosses are all hovered at once; the topmost, drawn
        // last, is the one focused and the only one to show its reading.
        let mut hovered = None;
        // The reference's first, so the edit's, which move, draw over them,
        // and the focused last of all, so it is found among crosses on a stack.
        let mut marks: Vec<(bool, usize)> = [true, false]
            .into_iter()
            .flat_map(|reference| {
                (0..colors[usize::from(reference)].len()).map(move |i| (reference, i))
            })
            .collect();
        marks.sort_by_key(|&(reference, index)| focused(reference, index));
        for (reference, index) in marks {
            let side = usize::from(reference);
            let (rgb, (at, outward)) = (colors[side][index], crosses[side][index]);
            sample_mark(painter, at, reference);
            if let Some(outward) = outward {
                let tip = at + outward * (POINT_ARM + 1. + SAMPLE_ARROW);
                arrowhead(painter, tip, outward, SAMPLE_ARROW, sample_inks(reference));
            }
            let reach = Rect::from_center_size(at, Vec2::splat(2. * POINT_ARM + space::XS));
            let mark = ui.interact(
                reach.intersect(plot),
                sample_mark_id(reference, index),
                Sense::hover(),
            );
            let name = point_name(reference, index, colors[side].len());
            mark.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &name));
            if mark.hovered() {
                hovered = Some((mark, reference, rgb, index));
            }
        }
        let (mark, reference, rgb, index) = hovered?;
        let side = usize::from(reference);
        // The other photo's point to compare this one with, when it has only
        // one.
        let other = match &colors[1 - side][..] {
            [other] => Some((if reference { "Sample" } else { "Reference" }, *other)),
            _ => None,
        };
        let title = if reference { "Reference" } else { "Sample" };
        mark.on_hover_ui(|ui| sample_reading_ui(ui, title, rgb, other));
        Some((reference, index))
    }

    /// The scope's buttons in the top right of its `row`: "2×" in the corner
    /// and the sample points' crosshair beside it, drawn as the panels' tool
    /// buttons are, bare until hovered and pressed while on, so they stay quiet
    /// beside the trace.
    fn vectorscope_buttons(&mut self, ui: &mut egui::Ui, row: Rect) {
        let zoom =
            Rect::from_min_size(row.right_top() - Vec2::new(BUTTON, 0.), Vec2::splat(BUTTON));
        let sample = zoom.translate(Vec2::new(-(BUTTON + space::XXS), 0.));
        let on = self.view.sample_points.on();
        let tip = if on {
            "Hide sample points · Esc"
        } else {
            "Sample points: click the photo (or reference) to track a color"
        };
        let (clicked, ink) =
            corner_toggle(ui, sample, sample_button_id(), on, "Sample Points", tip);
        icons::paint_at(ui.painter(), Icon::Crosshair, sample.center(), ICON, ink);
        if clicked {
            self.toggle_sample_points();
        }

        let zoomed = self.view.vectorscope.zoomed;
        let tip = if zoomed {
            "Reset zoom (1×)"
        } else {
            "Zoom 2×"
        };
        let (clicked, ink) = corner_toggle(ui, zoom, zoom_button_id(), zoomed, "Zoom 2×", tip);
        let font = egui::FontId::proportional(text::SMALL);
        ui.painter()
            .text(zoom.center(), egui::Align2::CENTER_CENTER, "2×", font, ink);
        if clicked {
            self.view.vectorscope.zoomed = !zoomed;
        }
    }

    /// The name of `mask`, whose selection the scope shows, in the top left of
    /// the scope's `row`, across from its buttons and quieter: it says what the
    /// trace is. It is also a toggle: a click pins the scope to the mask, and it
    /// shows pressed until a second click unpins it ([`Editor::scope_pin`]). A long name is
    /// cut short with an ellipsis, clear of `circle`, the rim and its keys by
    /// their centre and reach; the hover shows it whole.
    fn vectorscope_mask_label(
        &mut self,
        ui: &mut egui::Ui,
        row: Rect,
        mask: usize,
        (centre, reach): (Pos2, f32),
    ) {
        let Some(group) = self.document.edit.recipe().masks.get(mask) else {
            return;
        };
        let name = group.display_name(mask);
        let pinned = self.scope_pin() == Some(mask);
        let palette = theme::palette(ui.ctx());
        let pad = Vec2::new(2. * space::XS, space::XXS);
        let font = egui::FontId::proportional(text::SMALL);
        let height = ui.fonts_mut(|f| f.row_height(&font));
        // Centred on the buttons' row across from it.
        let top = row.top() + ((BUTTON - height - pad.y) / 2.).max(0.);
        // The widest it can be with its bottom right corner outside the circle.
        let below = centre.y - (top + height + pad.y);
        let beside = (reach * reach - below.max(0.).powi(2)).max(0.).sqrt();
        let widest = (centre.x - beside - space::XXS - row.left()).max(0.) - pad.x;
        // Laid out twice, as the ink depends on the hover the size decides.
        let layout = |ui: &egui::Ui, ink: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), font.clone(), ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(widest.max(height * 2.));
            ui.painter().layout_job(job)
        };
        let size = layout(ui, Color32::PLACEHOLDER).size() + pad;
        let rect = Rect::from_min_size(egui::pos2(row.left(), top), size);
        let response = ui.interact(rect, mask_label_id(), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), pinned, &name)
        });
        // Pressed and bright while pinned, as the scope's corner toggles are.
        let hovered = response.hovered() && ui.is_enabled();
        let fill = if pinned {
            palette.tone(Tone::PRESSED)
        } else if hovered {
            palette.tone(Tone::OUTLINE)
        } else {
            palette.tone(Tone::CARD)
        };
        let ink = palette.tone(if pinned || hovered {
            Tone::STRONG
        } else {
            Tone::MUTED
        });
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
        let galley = layout(ui, ink);
        ui.painter().galley(
            rect.center() - galley.size() / 2.,
            galley,
            Color32::PLACEHOLDER,
        );
        let tip = if pinned {
            format!("Pinned to {name} · Click to unpin")
        } else {
            format!("Showing {name} · Click to pin")
        };
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if response.clicked() {
            self.set_scope_pin((!pinned).then_some(mask));
        }
    }

    /// The grip along the bottom edge of `card`, the scope's card: dragging it
    /// makes the scope taller or shorter, from [`MIN_SIDE`] to `widest`, the
    /// largest the panel and window allow ([`Self::vectorscope_ui`]), and a
    /// double-click puts it back to [`DEFAULT_SIDE`]. Like the panel's own edge,
    /// it shows only under the pointer. It lies over the card's padding, so a
    /// right-click on it offers what one elsewhere on the card does, and only
    /// the primary button resizes. `side` is the side drawn this frame.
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
        let primary = egui::PointerButton::Primary;
        if response.drag_started_by(primary) {
            ui.data_mut(|d| d.insert_temp(start, side));
        }
        if response.dragged_by(primary)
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
        context_menu(&response, |ui| {
            menu_width(ui, 200.);
            self.scope_menu_items(ui);
        });
        if response.hovered() || response.dragged_by(primary) {
            let palette = theme::palette(ui.ctx());
            let tone = if response.dragged() {
                Tone::SOFT
            } else {
                Tone::OUTLINE_STRONG
            };
            let grip = Rect::from_center_size(
                egui::pos2(card.center().x, card.bottom() + space::XS),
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

    /// Only green's and magenta's limits lie far enough beyond the rim to be
    /// marked, each between its neighbours on the hexagon; and no sRGB color, a
    /// grid through the whole cube, plots beyond the hexagon, so a marked corner
    /// is sRGB's limit in its direction.
    #[test]
    fn srgb_limits_are_marked_where_they_pass_the_rim() {
        let marked: Vec<[f32; 2]> = limit_corners().iter().map(|c| c[1]).collect();
        assert_eq!(marked, [chroma([1., 0., 1.]), chroma([0., 1., 0.])]);
        assert_eq!(
            limit_corners()[1],
            [
                chroma([0., 1., 1.]),
                chroma([0., 1., 0.]),
                chroma([1., 1., 0.])
            ]
        );
        let hexagon = TARGETS.map(chroma);
        let steps = 16;
        for r in 0..=steps {
            for g in 0..=steps {
                for b in 0..=steps {
                    let rgb = [r, g, b].map(|v| v as f32 / steps as f32);
                    let p = chroma(rgb);
                    for i in 0..6 {
                        // TARGETS run clockwise, so every color is on the right
                        // of each edge or on it.
                        let (a, z) = (hexagon[i], hexagon[(i + 1) % 6]);
                        let cross = (z[0] - a[0]) * (p[1] - a[1]) - (z[1] - a[1]) * (p[0] - a[0]);
                        assert!(cross <= 1e-5, "{rgb:?} plots beyond the hexagon");
                    }
                }
            }
        }
    }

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

    /// Compared, a color only the edit has is azure, one only the reference
    /// has is orange, one both hold as much of is the gray, and each is as
    /// bright as the stronger photo's light.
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
        let none = vec![0f32; n * n];
        assert_eq!(
            rgb(&color_image(&live, &none, false), cells[1]).1,
            0.,
            "clear where neither is"
        );
        let both = color_image(&live, &reference, false);
        assert!(near(rgb(&both, cells[0]).0, LIVE_AZURE, 1.));
        assert!(near(rgb(&both, cells[1]).0, REFERENCE_INK, 1.));
        let (matched, light) = rgb(&both, cells[2]);
        assert!(near(matched, [LIVE_GRAY; 3], 0.8) && (light - 0.8).abs() < 0.01);
        // Half the reference's light: halfway from the gray to orange, at the
        // reference's brightness.
        let halfway = std::array::from_fn(|c| (LIVE_GRAY + REFERENCE_INK[c]) / 2.);
        assert!(near(rgb(&both, cells[3]).0, halfway, 1.));
        assert_eq!(color_image(&live, &reference, true).size, [n / 2; 2]);
    }

    /// The trace is in the hues it plots, red's cells reddish and the centre's
    /// near the gray, until a reference's trace shows beside it; then it is
    /// azure.
    #[test]
    fn the_trace_is_in_its_hues_until_a_reference_shows() {
        let n = VECTORSCOPE_CELLS;
        let (x, y) = Vectorscope::position(chroma([0.9, 0.2, 0.2]));
        let (red, middle) = ((y as usize, x as usize), (n / 2, n / 2));
        let mut live = vec![0f32; n * n];
        live[red.0 * n + red.1] = 1.;
        live[middle.0 * n + middle.1] = 1.;
        let reference = vec![0f32; n * n];
        let at = |image: &egui::ColorImage, (row, col): (usize, usize)| {
            let p = image.pixels[row * n + col];
            [p.r(), p.g(), p.b()].map(|v| f32::from(v) / 255.)
        };
        let hues = drawn_image(&live, None, false);
        let [r, g, b] = at(&hues, red);
        assert!(r > g + 0.3 && r > b + 0.3, "red: {:?}", [r, g, b]);
        // The middle cell lies half a cell off neutral: all but gray.
        let centre = at(&hues, middle);
        assert!(
            (0..3).all(|c| (centre[c] - LIVE_GRAY).abs() < 0.02),
            "the centre: {centre:?}"
        );
        let beside = drawn_image(&live, Some(&reference), false);
        assert!((0..3).all(|c| (at(&beside, red)[c] - LIVE_AZURE[c]).abs() < 0.01));
        assert_eq!(drawn_image(&live, None, true).size, [n / 2; 2]);
    }

    /// The pointer's color is marked where it plots whenever that is on the
    /// scope, beyond the rim too, as pure green is unzoomed. Only off the
    /// scope, which a vivid color zoomed reaches, is it marked at the scope's
    /// edge in its direction, pointing outward, rather than clipped out of
    /// sight.
    #[test]
    fn a_pointer_off_the_scope_is_marked_at_its_edge_pointing_out() {
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let centre = plot.center();
        let point =
            |cbcr| centre + Vec2::new(1., -1.) * Vec2::from(chroma(cbcr)) * scale(plot, false);
        let green = point([0., 1., 0.]);
        assert!(
            (green - centre).length() > 0.5 * scale(plot, false),
            "past the rim"
        );
        assert_eq!(pointer_mark(plot, green), PointerMark::At(green));
        let PointerMark::Beyond { at, outward } = pointer_mark(plot, centre + Vec2::new(0., -300.))
        else {
            panic!("a color off the scope is marked as beyond it");
        };
        assert!(
            (at.x - centre.x).abs() < 1e-4 && plot.contains(at),
            "{at:?}"
        );
        assert!(at.y < plot.top() + 10., "at the top edge: {at:?}");
        assert!(
            (outward - Vec2::new(0., -1.)).length() < 1e-4,
            "{outward:?}"
        );
    }

    /// A sample point's cross shows where its color plots whenever that is on
    /// the scope, beyond the rim too. Off the scope, the cross stays whole
    /// inside it, on the line from the centre toward its color, with an
    /// arrowhead pointing out, so it isn't read as a color on the edge.
    #[test]
    fn a_sample_point_off_the_scope_is_marked_inside_it_pointing_out() {
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let centre = plot.center();
        let point =
            |rgb| centre + Vec2::new(1., -1.) * Vec2::from(chroma(rgb)) * scale(plot, false);
        let green = point([0., 1., 0.]);
        assert_eq!(sample_cross(plot, green), (green, None));
        let far = centre + Vec2::new(300., 0.);
        let (cross, outward) = sample_cross(plot, far);
        assert_eq!(outward, Some(Vec2::X));
        assert!(plot.shrink(POINT_ARM).contains(cross), "whole: {cross:?}");
        assert!(
            (cross.y - centre.y).abs() < 1e-4 && cross.x > centre.x,
            "{cross:?}"
        );
        // A color just inside the edge, too near it for the cross and its
        // dark edge to show whole, is off the scope as well.
        let near = Pos2::new(plot.right() - 3., centre.y);
        let (cross, outward) = sample_cross(plot, near);
        assert_eq!(outward, Some(Vec2::X));
        assert!(plot.shrink(POINT_ARM).contains(cross), "whole: {cross:?}");
    }

    /// The scope's card drawn in a panel 330 points wide, with `events`.
    fn card_frame(ctx: &egui::Context, e: &mut Editor, events: Vec<egui::Event>) {
        card_frame_enabled(ctx, e, events, true);
    }

    /// The scope's card as [`card_frame`] draws it, `enabled` or, as while
    /// Before shows alone, not.
    fn card_frame_enabled(
        ctx: &egui::Context,
        e: &mut Editor,
        events: Vec<egui::Event>,
        enabled: bool,
    ) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                events,
                ..Default::default()
            },
            |ui| {
                crate::app::ui::shots::panel(ui.ctx(), 330., |ui| {
                    let frame = e.begin_edit_frame();
                    e.scope_cards(ui, enabled);
                    e.finish_edit_frame(
                        frame,
                        crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                    );
                });
            },
        );
        output.textures_delta.clear();
    }

    /// One frame of the scope's card as [`card_frame`] draws it, and the
    /// shapes it painted, in paint order.
    fn card_shapes(ctx: &egui::Context, e: &mut Editor) -> Vec<egui::epaint::ClippedShape> {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                ..Default::default()
            },
            |ui| {
                crate::app::ui::shots::panel(ui.ctx(), 330., |ui| {
                    let frame = e.begin_edit_frame();
                    e.scope_cards(ui, true);
                    e.finish_edit_frame(
                        frame,
                        crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                    );
                });
            },
        );
        output.shapes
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

    /// The crosshair beside "2×" shows the sample points, and a second click
    /// hides them; the two buttons are alike, side by side.
    #[test]
    fn the_sample_button_shows_the_sample_points() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        let zoom = ctx.read_response(zoom_button_id()).expect("drawn").rect;
        let button = ctx.read_response(sample_button_id()).expect("drawn").rect;
        assert_eq!(button.size(), zoom.size());
        assert_eq!(button.top(), zoom.top());
        assert!(button.right() < zoom.left());
        let at = button.center();
        for on in [true, false] {
            card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
            card_frame(&ctx, &mut e, vec![press(at, true)]);
            card_frame(&ctx, &mut e, vec![press(at, false)]);
            assert_eq!(e.view.sample_points.on(), on);
        }
        assert!(!e.view.vectorscope.zoomed, "no click reached the scope");
    }

    /// Each sample point is marked where its photo's frame puts its color: the
    /// edit's moves with the next frame, the reference's is read from the
    /// reference's own render. Hidden, neither is marked; while Crop shows the
    /// photo uncropped, the edit's isn't.
    #[test]
    fn the_sample_points_are_marked_where_their_colors_land() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        e.toggle_sample_points();
        let flat = |rgb: [f32; 3]| crate::rendered::Rendered {
            width: 40,
            height: 30,
            pixels: vec![rgb; 1200],
        };
        let recipe = e.document.edit.recipe().clone();
        let marked = |e: &mut Editor, reference: bool| {
            card_frame(&ctx, e, vec![]);
            card_frame(&ctx, e, vec![]);
            ctx.read_response(sample_mark_id(reference, 0))
                .map(|r| r.rect.center())
        };
        let warm = [0.7, 0.45, 0.35];
        e.show_rendered(&flat(warm), recipe.clone());
        assert!(marked(&mut e, false).is_none(), "no point placed yet");
        e.view.sample_points = placed(true, Some([0.25, 0.5]), None);
        // The scope's measurement of the frame arrives on its worker.
        let start = std::time::Instant::now();
        let first = loop {
            if let Some(at) = marked(&mut e, false) {
                break at;
            }
            assert!(start.elapsed().as_secs() < 20, "no mark");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        e.show_rendered(&flat([0.45, 0.5, 0.7]), recipe.clone());
        let start = std::time::Instant::now();
        while marked(&mut e, false) == Some(first) {
            assert!(start.elapsed().as_secs() < 20, "the mark stayed");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        e.view.set_tool(Tool::Crop);
        assert!(marked(&mut e, false).is_none(), "hidden while Crop is open");
        e.view.set_tool(Tool::None);

        let reference = crate::catalog::PhotoId(9);
        e.show_reference(reference, e.document.full().unwrap().clone(), recipe);
        e.view.sample_points = placed(true, Some([0.25, 0.5]), Some((reference, [0.5, 0.5])));
        let start = std::time::Instant::now();
        while marked(&mut e, true).is_none() {
            assert!(start.elapsed().as_secs() < 20, "no reference mark");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(marked(&mut e, false).is_some());
        e.toggle_sample_points();
        assert!(marked(&mut e, false).is_none() && marked(&mut e, true).is_none());
        let _ = (e.core.vectorscope.stop(), e.core.reference_scope.stop());
    }

    /// Points of one color put their crosses on one another, all under the
    /// pointer at once: the topmost alone is focused and shows its reading,
    /// so the reading is the focused point's.
    #[test]
    fn of_crosses_on_one_another_the_topmost_alone_shows_its_reading() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        e.toggle_sample_points();
        let flat = crate::rendered::Rendered {
            width: 40,
            height: 30,
            pixels: vec![[0.7, 0.45, 0.35]; 1200],
        };
        let recipe = e.document.edit.recipe().clone();
        e.show_rendered(&flat, recipe);
        e.view.sample_points = crate::app::develop::sample_points::SamplePoints::placed(
            true,
            &[[0.2, 0.5], [0.7, 0.5]],
            None,
        );
        let start = std::time::Instant::now();
        let cross = loop {
            card_frame(&ctx, &mut e, vec![]);
            card_frame(&ctx, &mut e, vec![]);
            if let Some(mark) = ctx.read_response(sample_mark_id(false, 1)) {
                break mark.rect.center();
            }
            assert!(start.elapsed().as_secs() < 20, "no mark");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let first = ctx.read_response(sample_mark_id(false, 0)).unwrap().rect;
        assert_eq!(first.center(), cross, "the crosses on one another");
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(cross)]);
        for _ in 0..3 {
            card_frame(&ctx, &mut e, vec![]);
        }
        let points = &e.view.sample_points;
        assert!(points.focused(false, 1) && !points.focused(false, 0));
        assert!(
            points.faded(false, 0) && !points.faded(false, 1),
            "the other point fades back"
        );
        let open = |index| {
            ctx.read_response(sample_mark_id(false, index))
                .unwrap()
                .is_tooltip_open()
        };
        assert!(open(1), "the focused point's reading");
        assert!(!open(0), "and not the other's");
        let _ = e.core.vectorscope.stop();
    }

    /// Once a sample point is placed, a tick hangs under the histogram at its
    /// brightness, the scope's one missing axis, on the histogram's own scale:
    /// a brighter color further right, under the tones it has. Before a point
    /// is placed, with the points hidden, or with the histogram hidden, there
    /// is no tick.
    #[test]
    fn the_histogram_ticks_the_sample_points_brightness() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        e.toggle_sample_points();
        let flat = |v: f32| crate::rendered::Rendered {
            width: 40,
            height: 30,
            pixels: vec![[v; 3]; 1200],
        };
        let recipe = e.document.edit.recipe().clone();
        let tick = |e: &mut Editor| {
            card_frame(&ctx, e, vec![]);
            card_frame(&ctx, e, vec![]);
            ctx.read_response(brightness_mark_id(false, 0))
                .map(|r| r.rect)
        };
        e.show_rendered(&flat(0.25), recipe.clone());
        assert_eq!(tick(&mut e), None, "nothing until a point is placed");
        e.view.sample_points = placed(true, Some([0.5, 0.5]), None);
        let start = std::time::Instant::now();
        let dark = loop {
            if let Some(at) = tick(&mut e) {
                break at;
            }
            assert!(start.elapsed().as_secs() < 20, "no brightness tick");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        // Under the histogram, above the scope.
        let scope_mark = ctx.read_response(sample_mark_id(false, 0)).unwrap().rect;
        assert!(
            dark.bottom() < scope_mark.top(),
            "{dark:?} above {scope_mark:?}"
        );

        e.show_rendered(&flat(0.75), recipe);
        let start = std::time::Instant::now();
        let bright = loop {
            match tick(&mut e) {
                Some(at) if at != dark => break at,
                _ => {}
            }
            assert!(start.elapsed().as_secs() < 20, "the tick stayed");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            (bright.center().y - dark.center().y).abs() < 1e-3,
            "on one axis"
        );
        // A gray's brightness is its own value: a quarter and three quarters of
        // the way along the histogram, half its width apart.
        let apart = bright.center().x - dark.center().x;
        let card = ctx.read_response(resize_grip_id()).unwrap().rect;
        let well = card.width() - 2. * crate::app::ui::design::inset::ADJUSTMENT_CONTENT;
        assert!((apart - well / 2.).abs() < 1., "{apart} of {well}");

        // Disabled with the rest of the card, as while Before shows alone.
        card_frame_enabled(&ctx, &mut e, vec![], false);
        card_frame_enabled(&ctx, &mut e, vec![], false);
        let disabled = ctx.read_response(brightness_mark_id(false, 0)).unwrap();
        assert!(!disabled.enabled(), "disabled with the card");

        e.view.histogram_shown = false;
        assert_eq!(tick(&mut e), None, "hidden with the histogram");
        e.view.histogram_shown = true;
        assert!(tick(&mut e).is_some());
        e.toggle_sample_points();
        assert_eq!(tick(&mut e), None, "hidden with the points");
        let _ = e.core.vectorscope.stop();
    }

    /// The dot for the color under the pointer shows under the histogram
    /// whenever the pointer is over the photo, sample points or not, at that
    /// color's brightness; it goes when the pointer leaves the photo.
    #[test]
    fn the_histogram_dots_the_pointers_brightness_without_sample_points() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        assert!(!e.view.sample_points.on());
        let recipe = e.document.edit.recipe().clone();
        e.show_rendered(
            &crate::rendered::Rendered {
                width: 40,
                height: 30,
                pixels: vec![[0.25; 3]; 1200],
            },
            recipe,
        );
        let dot = |e: &mut Editor| {
            card_frame(&ctx, e, vec![]);
            card_frame(&ctx, e, vec![]);
            ctx.read_response(pointer_dot_id()).map(|r| r.rect)
        };
        assert_eq!(dot(&mut e), None, "nothing with the pointer off the photo");
        e.view.readout.at = Some([0.5, 0.5]);
        let start = std::time::Instant::now();
        let at = loop {
            if let Some(at) = dot(&mut e) {
                break at;
            }
            assert!(start.elapsed().as_secs() < 20, "no pointer dot");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        // A gray of a quarter sits a quarter of the way along the histogram.
        let card = ctx.read_response(resize_grip_id()).unwrap().rect;
        let inset = crate::app::ui::design::inset::ADJUSTMENT_CONTENT;
        let along = (at.center().x - card.left() - inset) / (card.width() - 2. * inset);
        assert!((along - 0.25).abs() < 0.01, "{along}");
        assert!(
            ctx.read_response(brightness_mark_id(false, 0)).is_none(),
            "no tick"
        );
        e.view.readout.at = None;
        assert_eq!(dot(&mut e), None, "gone when the pointer leaves");
        let _ = e.core.vectorscope.stop();
    }

    /// The pointer's marks draw over the sample points', on the scope and
    /// under the histogram, as the pointer may be finding which point is
    /// which.
    #[test]
    fn the_pointers_marks_draw_over_the_sample_points() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        e.view.vectorscope.shown = true;
        let recipe = e.document.edit.recipe().clone();
        e.show_rendered(
            &crate::rendered::Rendered {
                width: 40,
                height: 30,
                pixels: vec![[0.25; 3]; 1200],
            },
            recipe,
        );
        // The point and the pointer on one pixel of a flat photo, so their
        // marks lie on each other.
        e.view.sample_points = placed(true, Some([0.5, 0.5]), None);
        e.view.readout.at = Some([0.5, 0.5]);
        let start = std::time::Instant::now();
        loop {
            card_frame(&ctx, &mut e, vec![]);
            card_frame(&ctx, &mut e, vec![]);
            if ctx.read_response(pointer_dot_id()).is_some()
                && ctx.read_response(sample_mark_id(false, 0)).is_some()
            {
                break;
            }
            assert!(start.elapsed().as_secs() < 20, "no marks");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let shapes = card_shapes(&ctx, &mut e);
        let cross = ctx.read_response(sample_mark_id(false, 0)).unwrap().rect;
        let tick = ctx
            .read_response(brightness_mark_id(false, 0))
            .unwrap()
            .rect;
        let dot = ctx.read_response(pointer_dot_id()).unwrap().rect;
        let last = |within: Rect, circle: bool| {
            shapes
                .iter()
                .rposition(|s| match &s.shape {
                    egui::Shape::Circle(c) => circle && within.contains(c.center),
                    egui::Shape::LineSegment { points, .. } => {
                        !circle && within.contains(points[0].lerp(points[1], 0.5))
                    }
                    _ => false,
                })
                .unwrap()
        };
        assert!(
            last(cross, true) > last(cross, false),
            "the ring over the cross"
        );
        assert!(
            last(dot, true) > last(tick.union(dot), false),
            "the dot over the tick"
        );
        let _ = e.core.vectorscope.stop();
    }

    /// Sample points `on` or not, with the edit's at `edit` and the
    /// reference's at `reference`, as clicks would place them.
    fn placed(
        on: bool,
        edit: Option<[f32; 2]>,
        reference: Option<(crate::catalog::PhotoId, [f32; 2])>,
    ) -> crate::app::develop::sample_points::SamplePoints {
        let reference = reference
            .as_ref()
            .map(|(p, at)| (*p, std::slice::from_ref(at)));
        crate::app::develop::sample_points::SamplePoints::placed(on, edit.as_slice(), reference)
    }

    /// A photo's single point is compared with each of the other's; with
    /// several on both, none are paired, and with none on one, nothing is.
    #[test]
    fn a_single_point_is_paired_with_each_of_the_others() {
        assert_eq!(pairs(1, 1), [(0, 0)]);
        assert_eq!(pairs(3, 1), [(0, 0), (1, 0), (2, 0)]);
        assert_eq!(pairs(1, 2), [(0, 0), (0, 1)]);
        assert!(pairs(2, 3).is_empty());
        assert!(pairs(3, 0).is_empty() && pairs(0, 1).is_empty());
    }

    /// A sample point's reading gives its Melissa RGB and its hue angle, with
    /// how far it lies from the skin tone line near it, toward yellow above
    /// zero; far from it, no skin reading, and a neutral has no hue.
    #[test]
    fn a_sample_points_reading_places_it_against_the_skin_tone_line() {
        let skin = Reading::of([0.8, 0.6, 0.5]);
        let rgb = crate::app::develop::readout::melissa_percent([0.8, 0.6, 0.5]);
        assert_eq!(skin.melissa, rgb);
        assert!(skin.hue.is_some() && skin.skin.is_some(), "{skin:?}");
        assert!(Reading::of([0.8, 0.7, 0.4]).skin.unwrap() > 0., "yellower");
        assert!(Reading::of([0.8, 0.45, 0.45]).skin.unwrap() < 0., "redder");
        let blue = Reading::of([0.2, 0.3, 0.8]);
        assert!(blue.hue.is_some() && blue.skin.is_none());
        let gray = Reading::of([0.5; 3]);
        assert_eq!((gray.hue, gray.skin), (None, None));
    }

    /// A reading's brightness is the scope's own luma, and its saturation how
    /// far out it sits, as a percentage of the way to the rim.
    #[test]
    fn a_sample_points_reading_gives_its_brightness_and_saturation() {
        let white = Reading::of([1.; 3]);
        assert!((white.brightness - 100.).abs() < 1e-3 && white.saturation < 1e-3);
        let gray = Reading::of([0.5; 3]);
        assert!((gray.brightness - 50.).abs() < 1e-3);
        // Pure red reaches the rim in Cr: Cr is 0.5 there, the rim's reach.
        let red = Reading::of([1., 0., 0.]);
        assert!((red.brightness - 21.26).abs() < 1e-2, "{red:?}");
        let [cb, cr] = chroma([1., 0., 0.]);
        assert!((red.saturation - cb.hypot(cr) / 0.5 * 100.).abs() < 1e-3);
        // A darker shade of one color sits nearer the centre: shading moves a
        // point outward, not only its paint.
        assert!(Reading::of([0.4, 0.2, 0.2]).saturation < Reading::of([0.8, 0.4, 0.4]).saturation);
    }

    /// Against the other point, a reading says how much brighter and more
    /// saturated, signed under the column it is of, and toward which primary
    /// or secondary its hue lies; beside a neutral, which has no hue, the
    /// hue's is a dash.
    #[test]
    fn a_sample_point_is_compared_with_the_other() {
        let skin = [0.78, 0.58, 0.48];
        let compared = Comparison::of(Reading::of([0.7, 0.5, 0.42]), Reading::of(skin));
        assert!(
            compared.brightness < 0. && compared.saturation < 0.,
            "{compared:?}"
        );
        let [brightness, _, saturation] = compared.columns();
        assert!(
            brightness.starts_with('\u{2212}') && brightness.ends_with(" %"),
            "{brightness}"
        );
        assert!(
            saturation.starts_with('\u{2212}') && saturation.ends_with(" %"),
            "{saturation}"
        );
        let [brightness, _, saturation] =
            Comparison::of(Reading::of(skin), Reading::of([0.7, 0.5, 0.42])).columns();
        assert!(brightness.starts_with('+'), "{brightness}");
        assert!(saturation.starts_with('+'), "{saturation}");
        // Yellower skin lies toward yellow, redder toward red.
        let hue = |rgb| Comparison::of(Reading::of(rgb), Reading::of(skin)).columns()[1].clone();
        assert!(
            hue([0.8, 0.68, 0.42]).ends_with("° toward yellow"),
            "{}",
            hue([0.8, 0.68, 0.42])
        );
        assert!(
            hue([0.8, 0.45, 0.45]).ends_with("° toward red"),
            "{}",
            hue([0.8, 0.45, 0.45])
        );
        // Past red, nearer magenta than red, it lies toward magenta.
        assert!(
            hue([0.8, 0.3, 0.7]).ends_with("° toward magenta"),
            "{}",
            hue([0.8, 0.3, 0.7])
        );
        // The same color is the same in each.
        let same = Comparison::of(Reading::of(skin), Reading::of(skin)).columns();
        assert!(same.iter().all(|v| v == "Same"), "{same:?}");
        // Beside a neutral there is no hue to compare.
        let words = Comparison::of(Reading::of(skin), Reading::of([0.5; 3])).columns();
        assert_eq!(words[1], "—");
    }

    /// A sample point's hover as a tooltip draws it, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]): alone, skin near the line, a yellower skin,
    /// a sky far from it and a neutral gray; compared with the other point, a
    /// darker, redder skin, the reference against it, the same color, and a
    /// skin beside a neutral.
    #[test]
    fn shots_of_the_sample_reading() {
        let skin = [0.78, 0.58, 0.48];
        let shots = [
            ("sample-reading-skin", "Sample", skin, None),
            (
                "sample-reading-yellow",
                "Reference",
                [0.8, 0.68, 0.42],
                None,
            ),
            ("sample-reading-sky", "Sample", [0.35, 0.55, 0.85], None),
            ("sample-reading-neutral", "Sample", [0.5; 3], None),
            (
                "sample-reading-compared",
                "Sample",
                [0.62, 0.42, 0.38],
                Some(("Reference", skin)),
            ),
            (
                "sample-reading-compared-reference",
                "Reference",
                skin,
                Some(("Sample", [0.62, 0.42, 0.38])),
            ),
            (
                "sample-reading-compared-same",
                "Sample",
                skin,
                Some(("Reference", skin)),
            ),
            (
                "sample-reading-compared-neutral",
                "Sample",
                skin,
                Some(("Reference", [0.5; 3])),
            ),
        ];
        for (name, title, rgb, other) in shots {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(340., if other.is_some() { 170. } else { 150. }),
                |_, _| {},
                move |_, ctx| {
                    crate::app::ui::shots::panel(ctx, 320., |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            sample_reading_ui(ui, title, rgb, other);
                        });
                    });
                },
            );
        }
    }

    /// The brightness tick's hover as a tooltip draws it, for
    /// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): one point, both
    /// apart, and both matched.
    #[test]
    fn shots_of_the_brightness_tip() {
        let skin = [0.78, 0.58, 0.48];
        let darker = [0.62, 0.42, 0.38];
        for (name, colors) in [
            ("brightness-tip-one", [vec![skin], vec![]]),
            ("brightness-tip-apart", [vec![darker], vec![skin]]),
            ("brightness-tip-matched", [vec![skin], vec![skin]]),
            (
                "brightness-tip-several",
                [vec![darker, skin, [0.7, 0.5, 0.42]], vec![skin]],
            ),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(280., 110.),
                |_, _| {},
                move |_, ctx| {
                    crate::app::ui::shots::panel(ctx, 260., |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            brightness_tip_ui(ui, &colors);
                        });
                    });
                },
            );
        }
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
        let session = crate::app::develop::vectorscope_editor::view_to_session(e.view.vectorscope);
        assert_eq!(session.side, Some(widest as u16));
        let back = crate::app::develop::vectorscope_editor::view_from_session(&session);
        assert_eq!(back, e.view.vectorscope);
        // A double-click goes back to the default, which the session leaves out.
        let at = ctx.read_response(resize_grip_id()).unwrap().rect.center();
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(at)]);
        for _ in 0..2 {
            card_frame(&ctx, &mut e, vec![press(at, true)]);
            card_frame(&ctx, &mut e, vec![press(at, false)]);
        }
        assert_eq!(e.view.vectorscope.side, DEFAULT_SIDE);
        assert_eq!(
            crate::app::develop::vectorscope_editor::view_to_session(e.view.vectorscope).side,
            None
        );
        assert!(!e.view.vectorscope.zoomed, "no click reached the scope");
    }

    /// In a window too short for the scope the user chose, it is drawn smaller,
    /// leaving [`ROOM_BELOW`] for the panels under the card, and a drag can't
    /// make it larger than that; the size chosen is kept for a taller window.
    #[test]
    fn a_short_window_keeps_room_for_the_panels() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        e.view.vectorscope.side = 290;
        let height = 460.;
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., height))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    crate::app::ui::shots::panel(ui.ctx(), 330., |ui| {
                        let frame = e.begin_edit_frame();
                        e.scope_cards(ui, true);
                        e.finish_edit_frame(
                            frame,
                            crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                        );
                    });
                },
            );
            output.textures_delta.clear();
            ctx.read_response(resize_grip_id()).expect("drawn").rect
        };
        // A response is read from the frame before.
        frame(&mut e, vec![]);
        let grip = frame(&mut e, vec![]);
        // The grip reaches a little below the card; the card ends above it,
        // its padding below the scope inside the room left.
        let (_, below) = GRIP_REACH;
        let card_bottom = grip.bottom() - below;
        assert!(
            height - card_bottom >= ROOM_BELOW - crate::app::ui::design::space::XL,
            "card ends at {card_bottom}"
        );
        assert_eq!(e.view.vectorscope.side, 290, "the choice is kept");
        // Dragging further down stops at the largest that fits.
        let from = grip.center();
        let to = from + Vec2::new(0., 200.);
        frame(&mut e, vec![egui::Event::PointerMoved(from)]);
        frame(&mut e, vec![press(from, true)]);
        frame(
            &mut e,
            vec![egui::Event::PointerMoved(from + (to - from) / 2.)],
        );
        frame(&mut e, vec![egui::Event::PointerMoved(to)]);
        frame(&mut e, vec![press(to, false)]);
        frame(&mut e, vec![]);
        assert!(
            f32::from(e.view.vectorscope.side) < 290.,
            "{}",
            e.view.vectorscope.side
        );
    }

    /// The bottom edge lies over the card's padding: a right-button drag there
    /// leaves the size alone, and a right-click opens the card's menu.
    #[test]
    fn the_bottom_edge_resizes_only_by_the_primary_button() {
        let ctx = egui::Context::default();
        let mut e = editor_with_the_scope(&ctx);
        let secondary = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let from = ctx.read_response(resize_grip_id()).unwrap().rect.center();
        let to = from + Vec2::new(0., -30.);
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(from)]);
        card_frame(&ctx, &mut e, vec![secondary(from, true)]);
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(to)]);
        card_frame(&ctx, &mut e, vec![secondary(to, false)]);
        assert_eq!(e.view.vectorscope.side, DEFAULT_SIDE);
        assert!(!egui::Popup::is_any_open(&ctx), "a drag is no click");
        card_frame(&ctx, &mut e, vec![egui::Event::PointerMoved(from)]);
        card_frame(&ctx, &mut e, vec![secondary(from, true)]);
        card_frame(&ctx, &mut e, vec![secondary(from, false)]);
        card_frame(&ctx, &mut e, vec![]);
        assert!(egui::Popup::is_any_open(&ctx), "the card's menu");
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
    /// busiest cells', so one flat color doesn't hide the rest, and it is clear
    /// where there are none.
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
        assert_eq!(pixel([0., 1., 1.]), Color32::TRANSPARENT);
        // Zoomed, the middle half fills the image.
        assert_eq!(trace_image(&scope, true).size, [VECTORSCOPE_CELLS / 2; 2]);
        // An empty scope is clear.
        let empty = trace_image(&Vectorscope::of(&[]), false);
        assert!(empty.pixels.iter().all(|p| *p == Color32::TRANSPARENT));
    }

    /// The smoothing averages the cells it sums, so a cell on the grid's edge,
    /// where the most saturated reds and blues land, is not dimmed for having
    /// fewer neighbors.
    #[test]
    fn the_trace_is_as_bright_along_the_rim() {
        let n = VECTORSCOPE_CELLS;
        let flat = box_blur(&vec![1.; n * n], n);
        for (i, d) in flat.iter().enumerate() {
            assert!((d - 1.).abs() < 1e-6, "cell {i}: {d}");
        }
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

    /// The skin wedge holds the ColorChecker's skin patches, photographic skin
    /// from fair to deep and the extremes of NIST's measured skin, and leaves
    /// out what no longer looks like skin: gray, sallow yellow, magenta, red and
    /// skin pushed to a painted saturation.
    #[test]
    fn the_skin_wedge_holds_skin_and_leaves_out_the_rest() {
        let srgb = |hex: u32| [16, 8, 0].map(|s| ((hex >> s) & 0xff) as f32 / 255.);
        let wedge = |rgb: [f32; 3]| in_skin_wedge(chroma(rgb));
        // The ColorChecker's light and dark skin, photographic swatches from
        // fair to deep, and NIST's reddest, yellowest and darkest measured
        // skin ([`SKIN_HUES`]).
        for hex in [
            0xc29682, 0x735244, 0xd1a38c, 0xb37a62, 0x8a5a44, 0xe8beac, 0xb58f85, 0xb49377,
            0xc3a58b,
        ] {
            assert!(wedge(srgb(hex)), "{hex:06x}");
        }
        for (what, rgb) in [
            ("gray", [0.5, 0.5, 0.5]),
            ("sallow", srgb(0xc8b450)),
            ("magenta", srgb(0xc06090)),
            ("red", [1., 0., 0.]),
            ("painted", srgb(0xf07820)),
        ] {
            assert!(!wedge(rgb), "{what}");
        }
    }

    /// The skin wedge's tip shows where the outline is drawn: on the skin tone
    /// line inside the wedge, read back from the point the scope draws it at,
    /// and not beside it, at its centre or past its outer edge.
    #[test]
    fn the_skin_tip_shows_inside_the_outlined_wedge() {
        let (centre, scale) = (Pos2::new(160., 140.), 282.);
        let draw = |[cb, cr]: [f32; 2]| centre + Vec2::new(cb, -cr) * scale;
        let at = |degrees: f32, chroma: f32| {
            let a = degrees.to_radians();
            in_skin_wedge(chroma_at(
                draw([chroma * a.cos(), chroma * a.sin()]),
                centre,
                scale,
            ))
        };
        assert!(at(SKIN_TONE_DEGREES, 0.1));
        assert!(at(SKIN_TONE_DEGREES, 0.14));
        assert!(!at(SKIN_TONE_DEGREES, 0.01), "the centre");
        assert!(!at(SKIN_TONE_DEGREES, 0.17), "painted");
        assert!(!at(100., 0.1), "redder");
        assert!(!at(150., 0.1), "yellower");
        let outline = skin_outline(centre, scale);
        let corner = chroma_at(outline[0], centre, scale);
        assert!(corner[0].hypot(corner[1]) > 0.14 && corner[0] < 0. && corner[1] > 0.);
    }

    /// The histogram and the vectorscope under it as Develop's right panel draws
    /// them, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): a typical photo,
    /// zoomed, with the skin wedge, in the narrowest panel, dragged to its
    /// smallest and to the panel's width, with no photo yet, and in Reference
    /// View with and without the reference's trace.
    #[test]
    fn shots_of_the_vectorscope() {
        use crate::app::develop::vectorscope::VectorscopeView;
        let shown = VectorscopeView {
            shown: true,
            ..Default::default()
        };
        let traced = VectorscopeView {
            reference_trace: true,
            ..shown
        };
        for (name, width, view, photo) in [
            ("vectorscope", 330., shown, true),
            ("vectorscope-pointer", 330., shown, true),
            ("vectorscope-pointer-green", 330., shown, true),
            (
                "vectorscope-sample-point-beyond",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-pointer-beyond",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-skin-tip",
                330.,
                VectorscopeView {
                    skin_wedge: true,
                    ..shown
                },
                true,
            ),
            ("vectorscope-clipping", 330., shown, true),
            ("vectorscope-reference-hues", 330., shown, true),
            ("vectorscope-reference", 330., traced, true),
            (
                "vectorscope-reference-same",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..traced
                },
                true,
            ),
            (
                "vectorscope-reference-zoomed",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..traced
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
                "vectorscope-skin-wedge",
                300.,
                VectorscopeView {
                    skin_wedge: true,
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
            ("vectorscope-sample-point", 330., shown, true),
            (
                "vectorscope-sample-point-zoomed",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-sample-point-smallest",
                330.,
                VectorscopeView {
                    side: MIN_SIDE,
                    ..shown
                },
                true,
            ),
            ("vectorscope-reference-sample-points", 330., shown, true),
            (
                "vectorscope-reference-sample-points-traced",
                330.,
                VectorscopeView {
                    reference_trace: true,
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            ("vectorscope-mask-sample-point", 330., shown, true),
            ("vectorscope-sample-points-several", 330., shown, true),
            (
                "vectorscope-sample-points-several-zoomed",
                330.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-reference-sample-points-several",
                330.,
                shown,
                true,
            ),
            ("vectorscope-sample-points-spread", 330., shown, true),
            ("vectorscope-mask", 330., shown, true),
            ("vectorscope-mask-long-name", 300., shown, true),
            ("vectorscope-mask-empty", 330., shown, true),
            ("vectorscope-mask-pinned", 330., shown, true),
            ("vectorscope-mask-pinned-long-name", 300., shown, true),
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
            // The skin tip's shot rests the pointer inside the skin wedge.
            let pointer = (name == "vectorscope-skin-tip").then_some(egui::pos2(162., 222.));
            crate::app::ui::shots::shot_hovering(
                name,
                Vec2::new(width + 20., 560.),
                pointer,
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
                    if name.contains("pinned") {
                        // Pinned, then back to the whole photo's controls.
                        e.set_scope_pin(Some(0));
                        e.view.set_tool(Tool::None);
                    }
                    // As the render's frame, of the edit with its mask.
                    let rendered = e.effective_recipe();
                    e.show_rendered(&out, rendered);
                    if name.contains("reference") {
                        // A reference with another white balance and more vibrance: its
                        // trace sits apart from the edit's.
                        // The "same" shot's reference is the edit itself, so
                        // with its trace shown, it and the edit's match as white.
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
                    }
                    if name.contains("sample") {
                        // On the skin, a fifth of the way across, and on the
                        // reference's, a little further in.
                        use crate::app::develop::sample_points::SamplePoints;
                        let reference = name
                            .contains("reference")
                            .then_some((crate::catalog::PhotoId(9), &[[0.3, 0.55]][..]));
                        e.view.sample_points = SamplePoints::placed(true, &[[0.2, 0.5]], reference);
                        if name == "vectorscope-mask-sample-point" {
                            // The mask tool leaves the scope marking the point.
                            e.view.sample_points = SamplePoints::placed(true, &[[0.2, 0.5]], None);
                        }
                        if name.contains("sample-points-spread") {
                            // On the skin, the blue and the green.
                            let spread = [[0.2, 0.5], [0.7, 0.35], [0.7, 0.65]];
                            e.view.sample_points = SamplePoints::placed(true, &spread, reference);
                        }
                        if name.contains("sample-points-several") {
                            // Three places across the skin, and the
                            // reference's one joined to each.
                            let skin = [[0.15, 0.45], [0.2, 0.5], [0.25, 0.6]];
                            e.view.sample_points = SamplePoints::placed(true, &skin, reference);
                        }
                    }
                    // The reference is measured once its trace or a point
                    // on it reads it.
                    let start = std::time::Instant::now();
                    while e.reference_scope_due().is_some()
                        && e.core
                            .reference_scope
                            .shown(e.reference_scope_due())
                            .is_none()
                    {
                        assert!(start.elapsed().as_secs() < 20, "no reference scope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    if name == "vectorscope-pointer" {
                        // The pointer on the skin, a fifth of the way across.
                        e.view.readout.at = Some([0.2, 0.5]);
                    }
                    if name == "vectorscope-sample-point-beyond" {
                        // On the strip of vivid hues, off the zoomed scope.
                        use crate::app::develop::sample_points::SamplePoints;
                        e.view.sample_points = SamplePoints::placed(true, &[[0.1, 0.05]], None);
                    }
                    if name == "vectorscope-pointer-green" {
                        // On the strip's green, past the rim but on the scope.
                        e.view.readout.at = Some([0.333, 0.05]);
                    }
                    if name == "vectorscope-pointer-beyond" {
                        // On the strip of vivid hues along the top, beyond the
                        // zoomed rim.
                        e.view.readout.at = Some([0.1, 0.05]);
                    }
                    // The worker's first scope, before the shot draws.
                    let start = std::time::Instant::now();
                    while e.core.vectorscope.shown(e.vectorscope_due()).is_none() {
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
                        e.finish_edit_frame(
                            frame,
                            crate::app::develop::editing::frame_input_from_ctx(ctx),
                        );
                    });
                },
            );
        }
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
        e.select_mask(Some(0), None);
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
            if e.core
                .vectorscope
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
        // Across from the button, on its middle.
        let label = ctx.read_response(mask_label_id()).unwrap().rect;
        let zoom = ctx.read_response(zoom_button_id()).unwrap().rect;
        assert!(
            (label.center().y - zoom.center().y).abs() < 0.5,
            "{label:?} {zoom:?}"
        );
        assert!(label.right() < zoom.left());
        e.view.vectorscope.mask_only = false;
        assert!(!labelled(&mut e));
        let _ = e.core.vectorscope.stop();
    }

    /// While the scope kept from before a mask was deleted waits for a frame
    /// of the new mask list, its label names the pinned mask by its place in
    /// the new list, not the index it was measured at.
    #[test]
    fn a_kept_masks_scope_is_labelled_with_the_mask_now_pinned() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.shown = true;
        let half = |name: &str, invert| MaskGroup {
            name: name.into(),
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.45, 0.5],
                to: [0.55, 0.5],
            })],
            invert,
            ..Default::default()
        };
        e.document.edit.setup_mut().masks = vec![half("Left", false), half("Right", true)];
        e.set_scope_pin(Some(1));
        measured(&mut e);
        // The first mask goes, and the pin moves up with its own mask, before
        // a frame of the new list arrives.
        e.document.edit.setup_mut().masks.remove(0);
        e.set_scope_pin(Some(0));
        card_frame(&ctx, &mut e, vec![]);
        card_frame(&ctx, &mut e, vec![]);
        assert_eq!(e.core.vectorscope.current().and_then(|m| m.mask()), Some(1));
        assert!(
            ctx.read_response(mask_label_id()).is_some(),
            "the pinned mask is still named"
        );
        let _ = e.core.vectorscope.stop();
    }

    /// A click on the mask's name pins the scope to the mask: the name, and
    /// the mask's scope, stay once the Mask tool is closed, until a second
    /// click unpins it.
    #[test]
    fn clicking_the_masks_name_pins_the_scope_to_it() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.shown = true;
        let labelled = |e: &mut Editor| {
            measured(e);
            card_frame(&ctx, e, vec![]);
            card_frame(&ctx, e, vec![]);
            ctx.read_response(mask_label_id()).map(|r| r.rect.center())
        };
        select_skin_mask(&mut e, "vectorscope-mask");
        let at = labelled(&mut e).expect("labelled");
        let click = |e: &mut Editor| {
            card_frame(&ctx, e, vec![egui::Event::PointerMoved(at)]);
            card_frame(&ctx, e, vec![press(at, true)]);
            card_frame(&ctx, e, vec![press(at, false)]);
        };
        click(&mut e);
        assert_eq!(e.scope_pin(), Some(0));
        e.view.set_tool(Tool::None);
        assert!(
            labelled(&mut e).is_some(),
            "pinned, with the Mask tool closed"
        );
        assert_eq!(e.scope_mask(), Some(0));
        click(&mut e);
        assert_eq!(e.scope_pin(), None);
        assert!(labelled(&mut e).is_none(), "unpinned: the whole photo");
        let _ = e.core.vectorscope.stop();
    }

    /// The trace without and with the reference's beside it, on a reference
    /// unlike the edit and on one identical to it, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): of the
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
        let looks = [("hues", false), ("traced", true)];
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
                for (look_name, reference_trace) in looks {
                    let zoom = if zoomed { "-2x" } else { "" };
                    let name = format!("reference-look-{scene_name}{zoom}-{look_name}");
                    let view = VectorscopeView {
                        shown: true,
                        zoomed,
                        reference_trace,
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
                            while (e.reference_scope_due().is_some()
                                && e.core
                                    .reference_scope
                                    .shown(e.reference_scope_due())
                                    .is_none())
                                || e.core.vectorscope.shown(e.vectorscope_due()).is_none()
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
                                e.finish_edit_frame(
                                    frame,
                                    crate::app::develop::editing::frame_input_from_ctx(ctx),
                                );
                            });
                        },
                    );
                }
            }
        }
    }

    /// Develop's whole window in Reference View with three sample points on
    /// the edit and one on the reference, the rings on the photos and the
    /// crosses in the scope, then with one cross hovered and the other points
    /// faded back on the photos, for
    /// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
    #[test]
    fn shots_of_sample_points_in_reference_view() {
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
                    let render = |r: &crate::model::recipe::Recipe| {
                        crate::develop::render(
                            &image,
                            &r.checked().unwrap(),
                            512,
                            rawmakase_cancel::Cancel::NEVER,
                        )
                        .unwrap()
                    };
                    let out = render(&recipe);
                    e.show_rendered(&out, recipe.clone());
                    let texture = |name: &str, out: &crate::rendered::Rendered| {
                        let image = egui::ColorImage::from_rgb(
                            [out.width as usize, out.height as usize],
                            &out.rgb8(),
                        );
                        ui.ctx()
                            .load_texture(name, image, egui::TextureOptions::LINEAR)
                            .into()
                    };
                    e.preview.texture = Some(texture("photo", &out));
                    let warmer = crate::model::recipe::Recipe {
                        temperature: 4300.,
                        vibrance: 0.3,
                        ..recipe
                    };
                    e.preview.reference.texture = Some(texture("reference", &render(&warmer)));
                    let reference = crate::catalog::PhotoId(9);
                    e.show_reference(reference, image.clone(), warmer);
                    e.view.sample_points = crate::app::develop::sample_points::SamplePoints::placed(
                        true,
                        &[[0.15, 0.45], [0.2, 0.5], [0.25, 0.6]],
                        Some((reference, &[[0.3, 0.55]])),
                    );
                    let start = std::time::Instant::now();
                    while e.core.vectorscope.shown(e.vectorscope_due()).is_none()
                        || e.core
                            .reference_scope
                            .shown(e.reference_scope_due())
                            .is_none()
                    {
                        assert!(start.elapsed().as_secs() < 30, "no scopes");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    e
                });
                e.draw(ui);
            });
        harness.run_steps(6);
        let image = harness.render().expect("wgpu could not draw the shot");
        image
            .save(dir.join("develop-sample-points-reference-view.png"))
            .expect("the shot");
        // The third skin point's cross hovered in the scope fades the other
        // points back on the photos and under the histogram.
        let cross = harness
            .ctx
            .read_response(sample_mark_id(false, 2))
            .expect("the third cross drawn")
            .rect
            .center();
        harness.hover_at(cross);
        harness.run_steps(3);
        let image = harness.render().expect("wgpu could not draw the shot");
        image
            .save(dir.join("develop-sample-points-focused.png"))
            .expect("the shot");
    }

    /// Develop's whole window with the vectorscope shown under the histogram, to
    /// judge its weight beside the photo and panels, and with either scope or
    /// both hidden, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]). It drives
    /// its own harness, as the whole window draws from a `Ui`.
    #[test]
    fn shots_of_develop_with_the_vectorscope() {
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("the shots folder");
        // A short window with the largest scope: it is drawn smaller, leaving
        // the panels under it a few rows.
        let short = (
            "develop-with-vectorscope-short-window",
            true,
            true,
            1000,
            false,
            600.,
        );
        for (name, histogram, vectorscope, side, hover_grip, height) in [
            (
                "develop-with-vectorscope",
                true,
                true,
                DEFAULT_SIDE,
                false,
                900.,
            ),
            (
                "develop-with-vectorscope-small",
                true,
                true,
                MIN_SIDE,
                true,
                900.,
            ),
            short,
            (
                "develop-vectorscope-alone",
                false,
                true,
                DEFAULT_SIDE,
                false,
                900.,
            ),
            (
                "develop-histogram-alone",
                true,
                false,
                DEFAULT_SIDE,
                false,
                900.,
            ),
            (
                "develop-without-scopes",
                false,
                false,
                DEFAULT_SIDE,
                false,
                900.,
            ),
        ] {
            develop_shot(
                &dir.join(format!("{name}.png")),
                histogram,
                vectorscope,
                side,
                hover_grip,
                height,
            );
        }
    }

    fn develop_shot(
        file: &std::path::Path,
        histogram: bool,
        vectorscope: bool,
        side: u16,
        hover_grip: bool,
        height: f32,
    ) {
        let mut editor: Option<Editor> = None;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(1440., height))
            .with_pixels_per_point(2.)
            .wgpu()
            .build_ui(move |ui| {
                let e = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                    crate::app::ui::icons::install(ui.ctx());
                    let session = crate::app::preferences::session::Session::default();
                    let mut e = Editor::with_context(ui.ctx(), None, session, None);
                    e.module = crate::app::Module::Develop;
                    e.view.histogram_shown = histogram;
                    e.view.vectorscope.shown = vectorscope;
                    e.view.vectorscope.side = side;
                    e.document.opened_at("/photos/Portrait.ARW".into());
                    // A real photo when RAWMAKASE_VECTORSCOPE_PHOTOS names one, its
                    // first path; else the synthetic scene.
                    let image = match std::env::var_os("RAWMAKASE_VECTORSCOPE_PHOTOS")
                        .and_then(|p| std::env::split_paths(&p).next())
                    {
                        Some(path) => std::sync::Arc::new(
                            crate::photo::open(&path, &crate::photo::LensProfiles::none())
                                .expect("the photo opens")
                                .develop(
                                    crate::camera_data::Decode::Half,
                                    rawmakase_cancel::Cancel::NEVER,
                                )
                                .expect("the photo develops"),
                        ),
                        None => scene(false),
                    };
                    let mut metadata = image.metadata.clone();
                    if metadata.iso == 0. {
                        metadata.iso = 100.;
                        metadata.focal = 50.;
                        metadata.aperture = 2.8;
                        metadata.shutter = 1. / 250.;
                    }
                    e.document.metadata = Some(metadata);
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
                    while vectorscope && e.core.vectorscope.shown(e.vectorscope_due()).is_none() {
                        assert!(start.elapsed().as_secs() < 20, "no vectorscope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    e
                });
                e.draw(ui);
            });
        harness.run_steps(6);
        if hover_grip && let Some(grip) = harness.ctx.read_response(resize_grip_id()) {
            harness.hover_at(grip.rect.center());
            harness.run_steps(2);
        }
        let image = harness.render().expect("wgpu could not draw the shot");
        image.save(file).expect("the shot");
    }

    /// The scopes' menu items, as the histogram's and the vectorscope's menus end,
    /// with both scopes shown and with the histogram hidden, for
    /// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
    #[test]
    fn shots_of_the_scope_menu_items() {
        for (name, histogram) in [
            ("scope-menu-both", true),
            ("scope-menu-histogram-hidden", false),
            ("vectorscope-menu", true),
            ("vectorscope-menu-reference-view", true),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(
                    320.,
                    if name.starts_with("vectorscope-menu") {
                        230.
                    } else {
                        90.
                    },
                ),
                move |e, _| {
                    e.view.histogram_shown = histogram;
                    e.view.vectorscope.shown = true;
                    if name == "vectorscope-menu-reference-view" {
                        e.toggle_reference_view();
                        e.view.vectorscope.reference_trace = true;
                    }
                },
                |e, ctx| {
                    egui::Area::new(egui::Id::new("menu"))
                        .fixed_pos(Pos2::new(10., 10.))
                        .show(ctx, |ui| {
                            egui::Frame::menu(ui.style()).show(ui, |ui| {
                                if name.starts_with("vectorscope-menu") {
                                    e.vectorscope_menu(ui);
                                } else {
                                    crate::app::ui::widgets::menu_width(ui, 200.);
                                    e.scope_menu_items(ui);
                                }
                            });
                        });
                },
            );
        }
    }
}
