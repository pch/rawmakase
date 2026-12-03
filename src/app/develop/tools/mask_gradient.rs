//! Linear and Radial Gradients on the photo: drawing a new one, its handles,
//! what dragging each does, and the outline it is drawn with. Positions are in
//! image space; sizes and turns are worked out in long-edge units
//! ([`LongEdge`]), so a circle stays round on any photo.
use crate::app::develop::tools::mask_tool::Kind;
#[cfg(doc)]
use crate::app::develop::tools::overlay;
use crate::model::image_frame::LongEdge;
use crate::model::masks::MaskShape;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Stroke};
use std::f32::consts::{PI, TAU};

/// A part of a gradient on the photo that a drag takes hold of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Handle {
    /// A linear gradient's full-effect line, dragged across the gradient.
    Start,
    /// A linear gradient's no-effect line, dragged across the gradient.
    End,
    /// The pin between a linear gradient's lines, which moves it.
    Middle,
    /// A radial gradient's centre, which moves it.
    Center,
    /// Either end of the ellipse's first or second axis, sizing that radius
    /// about the centre.
    Radius(usize),
    /// The inner ellipse, where the feather starts.
    Feather,
    /// Turning the gradient about its centre: a linear gradient's middle line,
    /// or the band just outside a radial gradient's edge.
    Turn,
}
/// How near a handle the pointer takes hold of it, in points.
pub(super) const HANDLE_REACH: f32 = 9.;
/// How near a line, or a radial gradient's edge, the pointer takes hold of it,
/// in points.
const LINE_REACH: f32 = 5.;
/// How far outside a radial gradient's edge a drag turns it, in points.
const TURN_REACH: f32 = 18.;
/// The narrowest a drag leaves a linear gradient, in long-edge units.
const MIN_WIDTH: f32 = 0.005;
/// Keeps an image-space position within the bounds `model::masks` accepts,
/// even when dragging far into the backdrop around a zoomed-out photo.
pub(super) fn clamp_pos(p: [f32; 2]) -> [f32; 2] {
    [p[0].clamp(-4., 4.), p[1].clamp(-4., 4.)]
}
/// Bounds `[min_x, min_y, max_x, max_y]` of all movable points in `shapes`,
/// for clamping a translation delta without distorting any shape.
pub(super) fn shape_bounds<'a>(
    shapes: impl IntoIterator<Item = &'a MaskShape>,
) -> Option<[f32; 4]> {
    let mut bounds: Option<[f32; 4]> = None;
    let mut include = |p: [f32; 2]| {
        bounds = Some(match bounds {
            None => [p[0], p[1], p[0], p[1]],
            Some([x0, y0, x1, y1]) => [x0.min(p[0]), y0.min(p[1]), x1.max(p[0]), y1.max(p[1])],
        });
    };
    for shape in shapes {
        match shape {
            MaskShape::Brush { strokes } => {
                for s in strokes {
                    for &p in s.points.iter() {
                        include(p);
                    }
                }
            }
            MaskShape::Linear { from, to } => {
                include(*from);
                include(*to);
            }
            MaskShape::Radial { center, .. } => include(*center),
            _ => {}
        }
    }
    bounds
}
/// Clamps a translation `delta` so every movable point in `shapes` stays within
/// `[-4, 4]` without distorting the shapes.
pub(super) fn clamp_delta<'a>(
    shapes: impl IntoIterator<Item = &'a MaskShape>,
    delta: [f32; 2],
) -> [f32; 2] {
    let Some([x0, y0, x1, y1]) = shape_bounds(shapes) else {
        return delta;
    };
    let axis = |d: f32, lo: f32, hi: f32| {
        let min_d = -4. - lo;
        let max_d = 4. - hi;
        if min_d <= max_d {
            d.clamp(min_d, max_d)
        } else {
            0.
        }
    };
    [axis(delta[0], x0, x1), axis(delta[1], y0, y1)]
}
/// `shape` moved by `delta` (image space); color and tone ranges and bitmaps stay.
pub(super) fn shifted(shape: &MaskShape, delta: [f32; 2]) -> MaskShape {
    let shift = |p: [f32; 2]| clamp_pos([p[0] + delta[0], p[1] + delta[1]]);
    let mut shape = shape.clone();
    match &mut shape {
        MaskShape::Brush { strokes } => {
            for s in strokes {
                s.points = s.points.iter().map(|p| shift(*p)).collect();
            }
        }
        MaskShape::Linear { from, to } => {
            *from = shift(*from);
            *to = shift(*to);
        }
        MaskShape::Radial { center, .. } => *center = shift(*center),
        _ => {}
    }
    shape
}
/// A gradient drawn by dragging from `start` to `end` (image space). A radial
/// one is centred on `start`. With `constrain` (Shift held, as in Lightroom) a
/// linear one runs straight across or straight down the photo, whichever is
/// nearer the drag, and a radial one is a circle.
pub(super) fn new_shape(
    kind: Kind,
    space: LongEdge,
    start: [f32; 2],
    end: [f32; 2],
    constrain: bool,
) -> MaskShape {
    match kind {
        Kind::Linear => {
            let start = clamp_pos(start);
            let mut end = clamp_pos(end);
            if constrain {
                let (a, b) = (space.to(start), space.to(end));
                let across = (b[0] - a[0]).abs() > (b[1] - a[1]).abs();
                end = if across {
                    [end[0], start[1]]
                } else {
                    [start[0], end[1]]
                };
            }
            MaskShape::Linear {
                from: start,
                to: if start == end {
                    let dy = if end[1] >= 3.9 { -0.1 } else { 0.1 };
                    clamp_pos([end[0], end[1] + dy])
                } else {
                    end
                },
            }
        }
        _ => {
            let center = clamp_pos(start);
            let (a, b) = (space.to(center), space.to(end));
            let (mut rx, mut ry) = ((b[0] - a[0]).abs(), (b[1] - a[1]).abs());
            if constrain {
                (rx, ry) = (rx.max(ry), rx.max(ry));
            }
            MaskShape::Radial {
                center,
                radii: [rx.clamp(0.01, 4.), ry.clamp(0.01, 4.)],
                angle: 0.,
                feather: 0.5,
            }
        }
    }
}
/// A point of a radial gradient's ellipse scaled by `scale`, at parameter `t`
/// radians from the end of its first axis, in long-edge units.
fn on_ellipse(c: [f32; 2], radii: [f32; 2], angle: f32, scale: f32, t: f32) -> [f32; 2] {
    let (s, co) = angle.to_radians().sin_cos();
    let (x, y) = (t.cos() * radii[0] * scale, t.sin() * radii[1] * scale);
    [c[0] + co * x - s * y, c[1] + s * x + co * y]
}
/// `p` relative to a radial gradient's centre `c`, along its two axes, in
/// long-edge units.
fn on_axes(c: [f32; 2], angle: f32, p: [f32; 2]) -> [f32; 2] {
    let (s, co) = angle.to_radians().sin_cos();
    let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
    [co * dx + s * dy, -s * dx + co * dy]
}
/// A radial gradient's ellipse, scaled by `scale`, on screen.
fn ring(
    center: [f32; 2],
    radii: [f32; 2],
    angle: f32,
    scale: f32,
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
) -> Vec<Pos2> {
    let c = space.to(center);
    (0..72)
        .map(|i| {
            let t = i as f32 / 72. * TAU;
            to_screen(space.from(on_ellipse(c, radii, angle, scale, t)))
        })
        .collect()
}
/// A linear gradient's three lines on screen: full effect, the middle, no effect.
/// Each reaches three long edges either way, past any photo.
fn linear_lines(
    from: [f32; 2],
    to: [f32; 2],
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
) -> [Vec<Pos2>; 3] {
    let (a, b) = (space.to(from), space.to(to));
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0].hypot(d[1]).max(1e-6);
    let n = [-d[1] / len * 3., d[0] / len * 3.];
    [0., 0.5, 1.].map(|t| {
        let m = [a[0] + d[0] * t, a[1] + d[1] * t];
        (-20..=20)
            .map(|k| {
                let s = k as f32 / 20.;
                to_screen(space.from([m[0] + n[0] * s, m[1] + n[1] * s]))
            })
            .collect()
    })
}
/// The handles drawn on a gradient, where they are on screen.
pub(super) fn handles(
    shape: &MaskShape,
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
) -> Vec<(Handle, Pos2)> {
    match shape {
        MaskShape::Linear { from, to } => vec![
            (Handle::Start, to_screen(*from)),
            (Handle::End, to_screen(*to)),
            (
                Handle::Middle,
                to_screen([(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.]),
            ),
        ],
        MaskShape::Radial {
            center,
            radii,
            angle,
            feather,
        } => {
            let c = space.to(*center);
            let at =
                |scale: f32, t: f32| to_screen(space.from(on_ellipse(c, *radii, *angle, scale, t)));
            let mut handles = vec![(Handle::Center, to_screen(*center))];
            for (k, t) in [(0, 0.), (1, 0.5), (0, 1.), (1, 1.5)] {
                handles.push((Handle::Radius(k), at(1., t * PI)));
            }
            // On the inner ellipse's diagonals, clear of the edge's handles
            // however small the feather. A feather near the whole radius leaves
            // them on the centre, and the slider to set it.
            if *feather < 0.95 {
                for t in [0.25, 0.75, 1.25, 1.75] {
                    handles.push((Handle::Feather, at(1. - feather, t * PI)));
                }
            }
            handles
        }
        _ => Vec::new(),
    }
}
/// What a press at `pos` on screen takes hold of on `shape`: the nearest
/// handle in reach, else a linear gradient's line or the band around a radial
/// gradient's edge that turns it, else, inside the gradient (within a radial
/// one's edge, between a linear one's outer lines), the whole gradient to move,
/// as its pin would.
pub(super) fn grip(
    shape: &MaskShape,
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
    to_image: &impl Fn(Pos2) -> [f32; 2],
    pos: Pos2,
) -> Option<Handle> {
    let nearest = |candidates: &mut dyn Iterator<Item = (Handle, f32)>, reach: f32| {
        candidates
            .filter(|(_, d)| *d < reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    };
    let handle = nearest(
        &mut handles(shape, space, to_screen)
            .into_iter()
            .map(|(h, at)| (h, at.distance(pos))),
        HANDLE_REACH,
    );
    if handle.is_some() {
        return handle;
    }
    match shape {
        MaskShape::Linear { from, to } => {
            let [start, middle, end] = linear_lines(*from, *to, space, to_screen);
            let line = nearest(
                &mut [
                    (Handle::Start, start),
                    (Handle::Turn, middle),
                    (Handle::End, end),
                ]
                .into_iter()
                .map(|(h, line)| (h, distance(&line, pos, false))),
                LINE_REACH,
            );
            // How far across from the full-effect line to the other: 0 to 1
            // between them. Measured on the photo, since a Transform can show
            // the lines askew to the gradient on screen.
            let (a, b, p) = (space.to(*from), space.to(*to), space.to(to_image(pos)));
            let d = [b[0] - a[0], b[1] - a[1]];
            let across = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1])
                / (d[0] * d[0] + d[1] * d[1]).max(1e-12);
            line.or(((0. ..=1.).contains(&across)).then_some(Handle::Middle))
        }
        MaskShape::Radial {
            center,
            radii,
            angle,
            ..
        } => {
            let edge = ring(*center, *radii, *angle, 1., space, to_screen);
            let d = distance(&edge, pos, true);
            if !contains(&edge, pos) {
                (d < TURN_REACH).then_some(Handle::Turn)
            } else if d < LINE_REACH {
                Some(Handle::Turn)
            } else {
                Some(Handle::Center)
            }
        }
        _ => None,
    }
}
/// The pointer over handle `h` of `shape`: a two-way arrow across what it
/// sizes, a four-way one where it moves, and none where it turns (the overlay
/// draws [`overlay::turn_cursor`] there instead).
pub(super) fn cursor(
    shape: &MaskShape,
    h: Handle,
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
    pointer: Pos2,
) -> CursorIcon {
    let across = match (shape, h) {
        (MaskShape::Linear { from, to }, Handle::Start | Handle::End) => {
            to_screen(*to) - to_screen(*from)
        }
        (
            MaskShape::Radial {
                center,
                radii,
                angle,
                ..
            },
            Handle::Radius(k),
        ) => {
            let c = space.to(*center);
            let t = if k == 0 { 0. } else { PI / 2. };
            to_screen(space.from(on_ellipse(c, *radii, *angle, 1., t))) - to_screen(*center)
        }
        (MaskShape::Radial { center, .. }, Handle::Feather) => pointer - to_screen(*center),
        (_, Handle::Turn) => return CursorIcon::None,
        _ => return CursorIcon::Move,
    };
    // Each two-way arrow covers the 45° around its own direction.
    let turn = across.y.atan2(across.x).to_degrees().rem_euclid(180.);
    match turn {
        t if !(22.5..157.5).contains(&t) => CursorIcon::ResizeHorizontal,
        t if t < 67.5 => CursorIcon::ResizeNwSe,
        t if t < 112.5 => CursorIcon::ResizeVertical,
        _ => CursorIcon::ResizeNeSw,
    }
}
/// Where `shape` turns about, on screen: a linear gradient's middle, a
/// radial gradient's centre.
pub(super) fn pivot(shape: &MaskShape, to_screen: &impl Fn([f32; 2]) -> Pos2) -> Option<Pos2> {
    match shape {
        MaskShape::Linear { from, to } => {
            Some(to_screen([(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.]))
        }
        MaskShape::Radial { center, .. } => Some(to_screen(*center)),
        _ => None,
    }
}
/// `original` with handle `h` dragged from `start` to `at` (image space).
///
/// As in Lightroom, a linear gradient's outer lines move only across it, each
/// on its own; its middle line turns it about its middle. A radial gradient's
/// edge handles size their own axis about the centre, its inner handles move
/// where the feather starts, and the band outside its edge turns it. Each
/// follows the pointer's movement, so taking hold a little off a handle does
/// not make it jump.
pub(super) fn move_handle(
    original: &MaskShape,
    h: Handle,
    space: LongEdge,
    start: [f32; 2],
    at: [f32; 2],
) -> MaskShape {
    let delta = [at[0] - start[0], at[1] - start[1]];
    let (s, p) = (space.to(start), space.to(at));
    // How far the pointer turned about `c`, in degrees, the short way round:
    // its angle passing ±180° is a small turn, not nearly a whole one the
    // other way.
    let turned = |c: [f32; 2]| {
        let before = (s[1] - c[1]).atan2(s[0] - c[0]);
        let after = (p[1] - c[1]).atan2(p[0] - c[0]);
        ((after - before).to_degrees() + 180.).rem_euclid(360.) - 180.
    };
    let mut shape = original.clone();
    match &mut shape {
        MaskShape::Linear { from, to } => {
            let (a, b) = (space.to(*from), space.to(*to));
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = d[0].hypot(d[1]).max(1e-6);
            let u = [d[0] / len, d[1] / len];
            let along = (p[0] - s[0]) * u[0] + (p[1] - s[1]) * u[1];
            // A line slides `t` along the gradient, stopping where it would
            // leave the bounds rather than being clamped off its path, which
            // would turn the gradient.
            let slide = |q: [f32; 2], t: f32| {
                let [lo, hi] = room(q, u, space);
                let t = t.max(lo).min(hi);
                clamp_pos(space.from([q[0] + u[0] * t, q[1] + u[1] * t]))
            };
            match h {
                // Neither line passes the other: the gradient keeps its direction.
                Handle::Start => *from = slide(a, along.min(len - MIN_WIDTH)),
                Handle::End => *to = slide(b, along.max(MIN_WIDTH - len)),
                Handle::Turn => {
                    let m = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
                    let turn = |q: [f32; 2], by: f32| {
                        let (sin, cos) = by.to_radians().sin_cos();
                        let (x, y) = (q[0] - m[0], q[1] - m[1]);
                        space.from([m[0] + cos * x - sin * y, m[1] + sin * x + cos * y])
                    };
                    let fits = |by: f32| {
                        [turn(a, by), turn(b, by)]
                            .iter()
                            .flatten()
                            .all(|v| (-4. ..=4.).contains(v))
                    };
                    // A turn that would take an end out of bounds stops where
                    // it still fits, keeping the gradient's width.
                    let mut by = turned(m);
                    if !fits(by) {
                        let (mut ok, mut out) = (0., by);
                        for _ in 0..24 {
                            let mid = (ok + out) / 2.;
                            if fits(mid) { ok = mid } else { out = mid }
                        }
                        by = ok;
                    }
                    (*from, *to) = (clamp_pos(turn(a, by)), clamp_pos(turn(b, by)));
                }
                _ => {
                    let d = clamp_delta(std::iter::once(original), delta);
                    *from = clamp_pos([from[0] + d[0], from[1] + d[1]]);
                    *to = clamp_pos([to[0] + d[0], to[1] + d[1]]);
                }
            }
        }
        MaskShape::Radial {
            center,
            radii,
            angle,
            feather,
        } => {
            let c = space.to(*center);
            let (ls, lp) = (on_axes(c, *angle, s), on_axes(c, *angle, p));
            match h {
                Handle::Radius(k) => {
                    // Signed movement along the grabbed side so clicking slightly
                    // inside a handle still shrinks all the way to the minimum
                    // and stays clamped past the centre.
                    radii[k] = (radii[k] + (lp[k] - ls[k]) * ls[k].signum()).clamp(0.005, 4.);
                }
                Handle::Feather => {
                    // Project movement along the grabbed handle's outward ray in
                    // ellipse-normalised space so clicking slightly inside a
                    // feather handle still reaches 100% feather and stays clamped
                    // past the centre.
                    let u = [ls[0] / radii[0], ls[1] / radii[1]];
                    let rs = u[0].hypot(u[1]);
                    let along = if rs > 1e-6 {
                        ((lp[0] - ls[0]) / radii[0] * u[0] + (lp[1] - ls[1]) / radii[1] * u[1]) / rs
                    } else {
                        (lp[0] / radii[0]).hypot(lp[1] / radii[1])
                    };
                    let inner = 1. - *feather + along;
                    *feather = (1. - inner).clamp(0., 1.);
                }
                Handle::Turn => {
                    *angle = (*angle + turned(c) + 180.).rem_euclid(360.) - 180.;
                }
                _ => *center = clamp_pos([center[0] + delta[0], center[1] + delta[1]]),
            }
        }
        _ => {}
    }
    shape
}
/// How far a point `q` may travel along the unit direction `u`, both in
/// long-edge units, back and forth, and stay within the image-space bounds
/// [`clamp_pos`] keeps to.
fn room(q: [f32; 2], u: [f32; 2], space: LongEdge) -> [f32; 2] {
    let scale = space.scale();
    let mut range = [f32::NEG_INFINITY, f32::INFINITY];
    for i in 0..2 {
        if u[i].abs() > 1e-9 {
            let (x, y) = (
                (-4. * scale[i] - q[i]) / u[i],
                (4. * scale[i] - q[i]) / u[i],
            );
            range = [range[0].max(x.min(y)), range[1].min(x.max(y))];
        }
    }
    range
}
/// A gradient's outline: Lightroom's three lines, or the ellipse and its feather.
pub(super) fn draw_shape(
    painter: &egui::Painter,
    shape: &MaskShape,
    space: LongEdge,
    to_screen: &impl Fn([f32; 2]) -> Pos2,
) {
    let line = |points: Vec<Pos2>, width: f32, closed: bool| {
        let (dark, light) = (
            Stroke::new(width + 1.5, Color32::from_black_alpha(100)),
            Stroke::new(width, Color32::from_white_alpha(220)),
        );
        if closed {
            painter.add(egui::Shape::closed_line(points.clone(), dark));
            painter.add(egui::Shape::closed_line(points, light));
        } else {
            painter.add(egui::Shape::line(points.clone(), dark));
            painter.add(egui::Shape::line(points, light));
        }
    };
    match shape {
        MaskShape::Linear { from, to } => {
            let lines = linear_lines(*from, *to, space, to_screen);
            for (points, width) in lines.into_iter().zip([1.2, 0.8, 1.2]) {
                line(points, width, false);
            }
        }
        MaskShape::Radial {
            center,
            radii,
            angle,
            feather,
        } => {
            for (scale, width) in [(1., 1.3), (1. - feather, 0.8)] {
                if scale > 0.01 {
                    line(
                        ring(*center, *radii, *angle, scale, space, to_screen),
                        width,
                        true,
                    );
                }
            }
        }
        _ => {}
    }
}
/// The shortest distance from `pos` to the line through `points`, joined back to
/// its first point when `closed`.
fn distance(points: &[Pos2], pos: Pos2, closed: bool) -> f32 {
    let back = closed.then(|| [points[points.len() - 1], points[0]]);
    points
        .windows(2)
        .map(|w| [w[0], w[1]])
        .chain(back)
        .map(|[a, b]| {
            let ab = b - a;
            let t = ((pos - a).dot(ab) / ab.length_sq().max(1e-9)).clamp(0., 1.);
            pos.distance(a + ab * t)
        })
        .fold(f32::INFINITY, f32::min)
}
/// Whether `pos` is inside the closed outline `points` (even-odd rule).
fn contains(points: &[Pos2], pos: Pos2) -> bool {
    let mut inside = false;
    let mut j = points.len() - 1;
    for (i, a) in points.iter().enumerate() {
        let b = points[j];
        if (a.y > pos.y) != (b.y > pos.y) && pos.x < (b.x - a.x) * (pos.y - a.y) / (b.y - a.y) + a.x
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_gradient_to_the_limit_translates_rigidly() {
        let shape = MaskShape::Linear {
            from: [3.2, 3.0],
            to: [3.6, 3.5],
        };
        let delta = clamp_delta(std::iter::once(&shape), [1.0, 2.0]);
        let MaskShape::Linear { from, to } = shifted(&shape, delta) else {
            panic!()
        };
        assert!((to[0] - 4.0).abs() < 1e-5 && (to[1] - 4.0).abs() < 1e-5);
        assert!(((to[0] - from[0]) - 0.4).abs() < 1e-5);
        assert!(((to[1] - from[1]) - 0.5).abs() < 1e-5);
    }

    /// A 3:2 photo drawn 600 × 400 points: one point is 1/600 of the long edge
    /// either way.
    fn space() -> LongEdge {
        LongEdge::new(1.5)
    }
    fn screen(p: [f32; 2]) -> Pos2 {
        Pos2::new(p[0] * 600., p[1] * 400.)
    }
    fn image(p: Pos2) -> [f32; 2] {
        [p.x / 600., p.y / 400.]
    }
    /// `shape` dragged on screen from `a` to `b` by what a press at `a` takes.
    fn drag(shape: &MaskShape, a: Pos2, b: Pos2) -> (Handle, MaskShape) {
        let h = grip(shape, space(), &screen, &image, a).expect("a press takes hold");
        (h, move_handle(shape, h, space(), image(a), image(b)))
    }
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }
    fn linear() -> MaskShape {
        // Down the photo from y = 100 to y = 300 points, at x = 300.
        MaskShape::Linear {
            from: [0.5, 0.25],
            to: [0.5, 0.75],
        }
    }
    fn radial(angle: f32) -> MaskShape {
        // 120 × 60 points about (300, 200).
        MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.2, 0.1],
            angle,
            feather: 0.5,
        }
    }

    use std::f32::consts::FRAC_1_SQRT_2;

    #[test]
    fn a_linear_gradients_outer_line_moves_only_across_it() {
        // Taken on its line well away from the handle, and dragged askew.
        let (h, moved) = drag(&linear(), Pos2::new(100., 300.), Pos2::new(160., 340.));
        assert_eq!(h, Handle::End);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        assert_eq!(from, [0.5, 0.25]);
        assert!(close(to[0], 0.5) && close(to[1], 0.85), "{to:?}");
        // The full-effect line stops short of the other one.
        let (h, moved) = drag(&linear(), Pos2::new(300., 100.), Pos2::new(300., 390.));
        assert_eq!(h, Handle::Start);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        assert_eq!(to, [0.5, 0.75]);
        assert!(from[1] < to[1], "{from:?}");
    }

    #[test]
    fn a_linear_gradients_middle_line_turns_it_about_its_middle() {
        // Middle at (300, 200); taken 100 points along the middle line and
        // carried a quarter turn round.
        let (h, moved) = drag(&linear(), Pos2::new(400., 200.), Pos2::new(300., 300.));
        assert_eq!(h, Handle::Turn);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        let (f, t) = (screen(from), screen(to));
        assert!(f.distance(Pos2::new(400., 200.)) < 0.01, "{f:?}");
        assert!(t.distance(Pos2::new(200., 200.)) < 0.01, "{t:?}");
        // The pin between the lines still moves it.
        let (h, _) = drag(&linear(), Pos2::new(300., 200.), Pos2::new(310., 200.));
        assert_eq!(h, Handle::Middle);
    }

    #[test]
    fn a_radial_gradients_edge_handle_sizes_its_axis_without_turning() {
        // The right handle, dragged outwards and down.
        let (h, moved) = drag(&radial(0.), Pos2::new(420., 200.), Pos2::new(450., 260.));
        assert_eq!(h, Handle::Radius(0));
        let MaskShape::Radial {
            center,
            radii,
            angle,
            ..
        } = moved
        else {
            panic!()
        };
        assert_eq!((center, angle), ([0.5, 0.5], 0.));
        assert!(close(radii[0], 0.25) && close(radii[1], 0.1), "{radii:?}");
        // The top handle sizes the other axis, from either end.
        let (h, moved) = drag(&radial(0.), Pos2::new(300., 140.), Pos2::new(300., 120.));
        assert_eq!(h, Handle::Radius(1));
        let MaskShape::Radial { radii, .. } = moved else {
            panic!()
        };
        assert!(close(radii[1], 80. / 600.), "{radii:?}");
    }

    #[test]
    fn the_band_outside_a_radial_gradients_edge_turns_it() {
        // Just outside the edge, clear of its handles: right of it, at 45° below.
        let outside = Pos2::new(300. + 128. * FRAC_1_SQRT_2, 200. + 64. * FRAC_1_SQRT_2);
        assert_eq!(
            grip(&radial(0.), space(), &screen, &image, outside),
            Some(Handle::Turn)
        );
        // Far outside takes nothing.
        assert_eq!(
            grip(&radial(0.), space(), &screen, &image, Pos2::new(500., 200.)),
            None
        );
        // Carried from the right of the centre to below it: a quarter turn.
        let (h, moved) = drag(&radial(0.), Pos2::new(430., 205.), Pos2::new(295., 330.));
        assert_eq!(h, Handle::Turn);
        let MaskShape::Radial { angle, radii, .. } = moved else {
            panic!()
        };
        assert!((angle - 90.).abs() < 5., "{angle}");
        assert_eq!(radii, [0.2, 0.1]);
        // Turning past a half turn stays within ±180°.
        let (_, moved) = drag(&radial(170.), Pos2::new(170., 195.), Pos2::new(305., 70.));
        let MaskShape::Radial { angle, .. } = moved else {
            panic!()
        };
        assert!(
            (-180. ..180.).contains(&angle) && (angle + 100.).abs() < 5.,
            "{angle}"
        );
    }

    #[test]
    fn a_radial_gradients_inner_handle_sets_its_feather() {
        // The inner ellipse is half the size; its handles sit on its diagonals.
        let inner = Pos2::new(300. + 60. * FRAC_1_SQRT_2, 200. + 30. * FRAC_1_SQRT_2);
        let (h, moved) = drag(
            &radial(0.),
            inner,
            Pos2::new(300., 200.) + (inner - Pos2::new(300., 200.)) * 0.5,
        );
        assert_eq!(h, Handle::Feather);
        let MaskShape::Radial { feather, radii, .. } = moved else {
            panic!()
        };
        assert!(close(feather, 0.75), "{feather}");
        assert_eq!(radii, [0.2, 0.1]);
        // Out to the edge and beyond leaves no feather.
        let (_, moved) = drag(&radial(0.), inner, Pos2::new(500., 300.));
        let MaskShape::Radial { feather, .. } = moved else {
            panic!()
        };
        assert_eq!(feather, 0.);
    }

    #[test]
    fn each_handle_shows_the_way_it_moves() {
        let at = |shape: &MaskShape, pos: Pos2| {
            let h = grip(shape, space(), &screen, &image, pos).unwrap();
            cursor(shape, h, space(), &screen, pos)
        };
        let r = radial(0.);
        assert_eq!(at(&r, Pos2::new(420., 200.)), CursorIcon::ResizeHorizontal);
        assert_eq!(at(&r, Pos2::new(300., 140.)), CursorIcon::ResizeVertical);
        assert_eq!(at(&r, Pos2::new(300., 200.)), CursorIcon::Move);
        assert_eq!(at(&r, Pos2::new(430., 205.)), CursorIcon::None);
        // Turned 45°, the first axis runs down to the right.
        let (s, c) = 45f32.to_radians().sin_cos();
        let end = Pos2::new(300. + 120. * c, 200. + 120. * s);
        assert_eq!(at(&radial(45.), end), CursorIcon::ResizeNwSe);
        assert_eq!(
            at(&linear(), Pos2::new(100., 300.)),
            CursorIcon::ResizeVertical
        );
    }

    #[test]
    fn an_outer_line_stopped_at_the_limit_keeps_the_gradients_direction() {
        // Near the corner of what the model accepts, dragged past it.
        let shape = MaskShape::Linear {
            from: [-3.8, -3.8],
            to: [-3.2, -3.5],
        };
        let space = LongEdge::new(1.);
        let moved = move_handle(&shape, Handle::Start, space, [-3.8, -3.8], [-4.4, -4.1]);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        assert_eq!(to, [-3.2, -3.5]);
        assert!(from.iter().all(|v| (-4. ..=4.).contains(v)), "{from:?}");
        let turn = |f: [f32; 2], t: [f32; 2]| (t[1] - f[1]).atan2(t[0] - f[0]);
        assert!(
            (turn(from, to) - turn([-3.8, -3.8], to)).abs() < 1e-4,
            "{from:?}"
        );
    }

    #[test]
    fn a_turn_stops_at_the_limit_rather_than_bend_the_gradient() {
        let shape = MaskShape::Linear {
            from: [3.5, 3.9],
            to: [3.9, 3.9],
        };
        let space = LongEdge::new(1.);
        // A quarter turn about the middle (3.7, 3.9) would put an end at y = 4.1.
        let moved = move_handle(&shape, Handle::Turn, space, [3.9, 3.9], [3.7, 4.1]);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        let len = |f: [f32; 2], t: [f32; 2]| (t[0] - f[0]).hypot(t[1] - f[1]);
        assert!((len(from, to) - 0.4).abs() < 1e-4, "{from:?} {to:?}");
        assert!(from.iter().chain(&to).all(|v| (-4. ..=4.).contains(v)));
    }

    #[test]
    fn a_turn_across_the_half_turn_stops_on_its_own_side() {
        // The pointer turns a little anticlockwise on screen (+9.6°), but its
        // angle about the middle passes ±180° on the way.
        let shape = MaskShape::Linear {
            from: [3.99, 3.5],
            to: [3.99, 3.875],
        };
        let moved = move_handle(
            &shape,
            Handle::Turn,
            LongEdge::new(1.),
            [3.4, 3.6875],
            [3.4, 3.5875],
        );
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        // Turned the pointer's way: the full-effect end moves right.
        assert!(from[0] > 3.99, "{from:?} {to:?}");
    }

    #[test]
    fn a_drag_inside_a_gradient_moves_it() {
        // Anywhere inside a radial gradient's edge, away from its handles.
        let (h, moved) = drag(&radial(0.), Pos2::new(330., 210.), Pos2::new(390., 250.));
        assert_eq!(h, Handle::Center);
        let MaskShape::Radial { center, radii, .. } = moved else {
            panic!()
        };
        assert!(close(center[0], 0.6) && close(center[1], 0.6), "{center:?}");
        assert_eq!(radii, [0.2, 0.1]);
        // Anywhere between a linear gradient's outer lines, off its middle one.
        let (h, moved) = drag(&linear(), Pos2::new(120., 150.), Pos2::new(180., 190.));
        assert_eq!(h, Handle::Middle);
        let MaskShape::Linear { from, to } = moved else {
            panic!()
        };
        assert!(close(from[0], 0.6) && close(from[1], 0.35), "{from:?}");
        assert!(close(to[0], 0.6) && close(to[1], 0.85), "{to:?}");
        // Outside the lines takes nothing.
        assert_eq!(
            grip(&linear(), space(), &screen, &image, Pos2::new(120., 60.)),
            None
        );
    }

    #[test]
    fn inside_a_linear_gradient_is_between_its_lines_as_shown() {
        // A view that shears the photo, as Transform can: the gradient runs
        // down the photo, its lines across it, but on screen the gradient
        // leans while the lines stay level.
        let sheared = |p: [f32; 2]| Pos2::new(p[0] * 600. + p[1] * 300., p[1] * 400.);
        let unsheared = |q: Pos2| {
            let y = q.y / 400.;
            [(q.x - y * 300.) / 600., y]
        };
        let at = |pos: Pos2| grip(&linear(), space(), &sheared, &unsheared, pos);
        // Between the level lines (y 100 to 300), off the middle one at y 200,
        // far left of the gradient's axis.
        assert_eq!(at(Pos2::new(100., 150.)), Some(Handle::Middle));
        // Above them, near where the axis would reach on screen.
        assert_eq!(at(Pos2::new(560., 80.)), None);
    }

    #[test]
    fn shift_draws_a_straight_linear_gradient() {
        let MaskShape::Linear { from, to } =
            new_shape(Kind::Linear, space(), [0.5, 0.2], [0.55, 0.8], true)
        else {
            panic!()
        };
        assert_eq!((from, to), ([0.5, 0.2], [0.5, 0.8]));
        let MaskShape::Linear { to, .. } =
            new_shape(Kind::Linear, space(), [0.5, 0.2], [0.9, 0.3], true)
        else {
            panic!()
        };
        assert_eq!(to, [0.9, 0.2]);
    }

    #[test]
    fn shift_draws_a_circle() {
        let MaskShape::Radial { radii, .. } =
            new_shape(Kind::Radial, space(), [0.5, 0.5], [0.6, 0.8], true)
        else {
            panic!()
        };
        assert!(close(radii[0], 0.2) && close(radii[1], 0.2), "{radii:?}");
    }

    #[test]
    fn a_radial_edge_handle_grabbed_inside_shrinks_to_minimum_and_stops_past_center() {
        let small = MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.05, 0.05],
            angle: 0.,
            feather: 0.5,
        };
        // Right edge handle is at (330, 200); click 7 pt inside it, then drag
        // past the centre to (290, 200).
        let (h, moved) = drag(&small, Pos2::new(323., 200.), Pos2::new(290., 200.));
        assert_eq!(h, Handle::Radius(0));
        let MaskShape::Radial { radii, .. } = moved else {
            panic!()
        };
        assert!(close(radii[0], 0.005), "{radii:?}");
        assert_eq!(radii[1], 0.05);
    }

    #[test]
    fn a_radial_feather_handle_grabbed_inside_reaches_full_feather_and_stays_clamped() {
        let small = MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.08, 0.08],
            angle: 0.,
            feather: 0.5,
        };
        // Inner ring is 24 pt from centre; click 8 pt inside the lower-right
        // feather handle (16 pt from centre) and drag across the centre.
        let start = Pos2::new(300. + 16. * FRAC_1_SQRT_2, 200. + 16. * FRAC_1_SQRT_2);
        let past = Pos2::new(300. - 20. * FRAC_1_SQRT_2, 200. - 20. * FRAC_1_SQRT_2);
        let (h, moved) = drag(&small, start, past);
        assert_eq!(h, Handle::Feather);
        let MaskShape::Radial { feather, .. } = moved else {
            panic!()
        };
        assert_eq!(feather, 1.);
    }
}
