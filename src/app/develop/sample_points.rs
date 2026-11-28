//! The vectorscope's sample points: up to [`MOST`] places on the photo, each
//! numbered, whose colors the scope marks, so a cheek or a sky can be followed
//! in the trace while a slider moves it, as Photoshop's Color Sampler follows
//! them in its Info panel.
//!
//! The scope's button next to 2× opens the tool ([`Tool::SamplePoints`]). With
//! it open, a click on the photo adds a point, a point dragged moves, and an
//! Alt-click on one removes it; Escape or the button puts the tool away, and the
//! points stay for the sliders. A point keeps its number while others come and
//! go, and a new one takes the lowest number free, so a label never moves to
//! another place.
//!
//! Each point's color is read from the frame the scope measures
//! ([`crate::app::develop::vectorscope::Frame`]), so it moves with every frame
//! the trace does, the drafts of a drag included, and lands on the trace where
//! those pixels are. It is the mean of the [`SIDE`] × [`SIDE`] pixels around the
//! point, as Photoshop's 3 by 3 Average reads them, so skin's grain doesn't
//! make it jitter. A point is placed by where it sits on the whole photo as
//! shown (0–1 across and down the crop), so a new crop moves it with the frame
//! rather than with what it marked.
//!
//! The points belong to the open photo; another photo starts with none. They are
//! a view of the photo, not part of its edit: no History step, nothing saved.
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::ui::design::text;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

/// The most sample points a photo has, as Photoshop's Color Sampler first had:
/// enough for skin, sky and a neutral, few enough to tell apart in the scope.
pub(in crate::app) const MOST: usize = 4;

/// The side of the square of the scope frame's pixels a point reads the mean of.
pub(in crate::app) const SIDE: u32 = 3;

/// How near the pointer must be to a point's centre, in points, to drag or
/// remove it.
const REACH: f32 = 8.;

/// The smallest ring a point is drawn with on the photo, in points: it is as
/// large as the pixels the point reads, or this.
const RING: f32 = 5.;

/// The places on the open photo whose colors the scope marks, each in its
/// numbered slot, as fractions across and down the whole photo shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct SamplePoints {
    slots: [Option<[f32; 2]>; MOST],
    /// The point being dragged, by its slot.
    dragged: Option<usize>,
}

impl SamplePoints {
    /// Each point with its slot; its number is one more.
    pub(in crate::app) fn iter(&self) -> impl Iterator<Item = (usize, [f32; 2])> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, at)| Some((i, (*at)?)))
    }
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }
    pub(in crate::app) fn is_full(&self) -> bool {
        self.slots.iter().all(Option::is_some)
    }
    /// Adds a point at `at`, in the lowest slot free: its slot, or `None` when
    /// every slot is taken.
    pub(in crate::app) fn add(&mut self, at: [f32; 2]) -> Option<usize> {
        let slot = self.slots.iter().position(Option::is_none)?;
        self.slots[slot] = Some(clamped(at));
        Some(slot)
    }
    /// Moves the point in `slot`, if there is one, to `at`.
    pub(in crate::app) fn move_to(&mut self, slot: usize, at: [f32; 2]) {
        if let Some(point) = self.slots.get_mut(slot).and_then(Option::as_mut) {
            *point = clamped(at);
        }
    }
    pub(in crate::app) fn remove(&mut self, slot: usize) {
        if let Some(point) = self.slots.get_mut(slot) {
            *point = None;
        }
        if self.dragged == Some(slot) {
            self.dragged = None;
        }
    }
    pub(in crate::app) fn clear(&mut self) {
        *self = Self::default();
    }
    /// The point nearest `pos` within [`REACH`], where the photo is drawn at
    /// `rect`.
    fn under(&self, pos: Pos2, rect: Rect) -> Option<usize> {
        self.iter()
            .map(|(slot, at)| (slot, on_screen(at, rect).distance(pos)))
            .filter(|(_, d)| *d <= REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(slot, _)| slot)
    }
}

fn clamped([u, v]: [f32; 2]) -> [f32; 2] {
    [u.clamp(0., 1.), v.clamp(0., 1.)]
}

/// Where `at` lies on the photo drawn at `rect`.
fn on_screen([u, v]: [f32; 2], rect: Rect) -> Pos2 {
    rect.min + Vec2::new(u * rect.width(), v * rect.height())
}

/// Where `pos` lies on the photo drawn at `rect`, as fractions across and down.
fn on_photo(pos: Pos2, rect: Rect) -> [f32; 2] {
    let d = pos - rect.min;
    [d.x / rect.width(), d.y / rect.height()]
}

/// The mean color of the [`SIDE`] × [`SIDE`] pixels of `frame` around `at`
/// (fractions across and down it), those beyond its edges left out: encoded
/// sRGB, 0–1. `None` for an empty frame.
pub(in crate::app) fn color_at(
    frame: &crate::rendered::Rendered,
    at: [f32; 2],
) -> Option<[f32; 3]> {
    let (w, h) = (frame.width, frame.height);
    if w == 0 || h == 0 || frame.pixels.len() < (w * h) as usize {
        return None;
    }
    let index = |f: f32, n: u32| ((f * n as f32).floor().max(0.) as u32).min(n - 1);
    let [x, y] = [index(at[0], w), index(at[1], h)];
    let reach = SIDE / 2;
    let mut sum = [0.; 3];
    let mut count = 0.;
    for row in y.saturating_sub(reach)..=(y + reach).min(h - 1) {
        for column in x.saturating_sub(reach)..=(x + reach).min(w - 1) {
            let pixel = frame.pixels[(row * w + column) as usize];
            for (s, v) in sum.iter_mut().zip(pixel) {
                *s += v;
            }
            count += 1.;
        }
    }
    Some(sum.map(|s| s / count))
}

impl Editor {
    /// Each sample point's color with its slot, from the scope's latest frame of
    /// the open photo; none before there is one. Hidden while Crop is open,
    /// whose frames show the photo uncropped, where the points don't sit.
    pub(in crate::app) fn sample_point_colors(&self) -> Vec<(usize, [f32; 3])> {
        let frame = self
            .preview
            .scope
            .as_ref()
            .filter(|f| self.document.full().is_some_and(|image| f.is_of(image)));
        let Some(frame) = frame.filter(|_| !self.view.is(Tool::Crop)) else {
            return Vec::new();
        };
        self.view
            .sample_points
            .iter()
            .filter_map(|(slot, at)| Some((slot, color_at(frame.pixels(), at)?)))
            .collect()
    }

    /// Opens the sample point tool, or puts it away.
    pub(in crate::app) fn toggle_sample_points(&mut self) {
        self.view.toggle(Tool::SamplePoints);
    }

    /// The sample point tool on the photo drawn at `rect`: a click adds a point,
    /// a drag moves the one it starts on, an Alt-click removes one. The tool
    /// owns the photo's clicks and drags meanwhile, so it neither pans nor zooms.
    pub(in crate::app) fn sample_points_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
    ) {
        let points = &mut self.view.sample_points;
        let alt = ui.input(|i| i.modifiers.alt);
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            points.dragged = points.under(origin, rect);
        }
        if let Some(slot) = points.dragged
            && let Some(pos) = response.interact_pointer_pos()
            && response.dragged()
        {
            points.move_to(slot, on_photo(pos, rect));
        }
        if response.drag_stopped() {
            points.dragged = None;
        }
        if response.clicked()
            && !crate::app::ui::widgets::context_clicked(response)
            && let Some(pos) = response.interact_pointer_pos()
        {
            match points.under(pos, rect) {
                Some(slot) if alt => points.remove(slot),
                // A click on a point leaves it where it is.
                Some(_) => {}
                None if !rect.contains(pos) || alt => {}
                None => {
                    if points.add(on_photo(pos, rect)).is_none() {
                        self.messages.warn(format!(
                            "{MOST} sample points at most: Alt-click one to remove it, \
                             or drag it to another place"
                        ));
                    }
                }
            }
        }
        if let Some(pos) = response.hover_pos() {
            let points = &self.view.sample_points;
            let over = points.under(pos, rect).is_some();
            ui.ctx().set_cursor_icon(if points.dragged.is_some() {
                egui::CursorIcon::Grabbing
            } else if over && !alt {
                egui::CursorIcon::Grab
            } else if !over && points.is_full() && rect.contains(pos) {
                egui::CursorIcon::NotAllowed
            } else {
                egui::CursorIcon::Crosshair
            });
        }
    }

    /// Draws the sample points on the photo drawn at `rect`, within `clip`: each
    /// a ring as wide as the pixels it reads, open in the middle so the color it
    /// marks shows, with its number. While no tool but theirs is open, and the
    /// scope shows.
    pub(in crate::app) fn sample_points_ui(&self, ui: &egui::Ui, rect: Rect, clip: Rect) {
        if !self.view.vectorscope.shown
            || !matches!(self.view.tool(), Tool::None | Tool::SamplePoints)
            || self.view.sample_points.is_empty()
        {
            return;
        }
        // As wide as the pixels it reads in the scope's frame, which is
        // `EDGE` pixels along the photo's long edge.
        let pixel = rect.width().max(rect.height()) / crate::app::develop::vectorscope::EDGE as f32;
        let ring = (pixel * SIDE as f32 / 2.).max(RING);
        let painter = ui.painter().with_clip_rect(clip);
        for (slot, at) in self.view.sample_points.iter() {
            marker(&painter, on_screen(at, rect), ring, slot + 1);
        }
    }
}

/// A point's mark on the photo: a white ring with a dark edge, readable on any
/// photo, short ticks out from it to find it by, and its `label` beside it.
fn marker(painter: &egui::Painter, at: Pos2, ring: f32, label: usize) {
    let dark = Color32::from_black_alpha(140);
    let light = Color32::from_white_alpha(235);
    let tick = ring * 0.6 + 2.;
    let ticks = [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y]
        .map(|axis| [at + axis * (ring + 1.), at + axis * (ring + 1. + tick)]);
    for (width, ink) in [(2.5, dark), (1., light)] {
        painter.circle_stroke(at, ring, Stroke::new(width, ink));
        for segment in ticks {
            painter.line_segment(segment, Stroke::new(width, ink));
        }
    }
    number(painter, at + Vec2::new(ring + 2., -(ring + 2.)), label);
}

/// A point's `label`, its number, with its bottom left corner at `corner`: white
/// on a dark edge, so it reads on any photo or trace.
pub(in crate::app) fn number(painter: &egui::Painter, corner: Pos2, label: usize) {
    let font = egui::FontId::proportional(text::SMALL);
    let label = label.to_string();
    let dark = Color32::from_black_alpha(150);
    for offset in [
        Vec2::new(1., 1.),
        Vec2::new(-1., 1.),
        Vec2::new(1., -1.),
        Vec2::new(-1., -1.),
    ] {
        let at = corner + offset * 0.75;
        painter.text(at, egui::Align2::LEFT_BOTTOM, &label, font.clone(), dark);
    }
    let light = Color32::from_white_alpha(240);
    painter.text(corner, egui::Align2::LEFT_BOTTOM, label, font, light);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point keeps its number while others come and go; a new one takes the
    /// lowest number free, and none is added past [`MOST`].
    #[test]
    fn points_keep_their_numbers() {
        let mut points = SamplePoints::default();
        for k in 0..MOST {
            assert_eq!(points.add([0.1 * k as f32, 0.5]), Some(k));
        }
        assert!(points.is_full());
        assert_eq!(points.add([0.9, 0.9]), None);
        points.remove(1);
        let slots: Vec<usize> = points.iter().map(|(s, _)| s).collect();
        assert_eq!(slots, [0, 2, 3]);
        assert_eq!(points.add([0.7, 0.7]), Some(1));
        assert_eq!(points.iter().nth(1), Some((1, [0.7, 0.7])));
        // Off the photo, a point stays at its edge.
        points.move_to(2, [1.5, -0.2]);
        assert_eq!(points.iter().nth(2), Some((2, [1., 0.])));
        points.clear();
        assert!(points.is_empty());
    }

    /// A point reads the mean of the 3 × 3 pixels around it, those beyond the
    /// frame's edges left out.
    #[test]
    fn a_point_reads_the_pixels_around_it() {
        let (w, h) = (8u32, 4u32);
        let pixels = (0..w * h)
            .map(|i| {
                let x = (i % w) as f32;
                [x / 10., 0.5, if i / w == 0 { 1. } else { 0. }]
            })
            .collect();
        let frame = crate::rendered::Rendered {
            width: w,
            height: h,
            pixels,
        };
        // Column 3, row 2: columns 2–4 and rows 1–3, none of them the top row.
        let mean = color_at(&frame, [3.5 / 8., 2.5 / 4.]).unwrap();
        assert!(
            (mean[0] - 0.3).abs() < 1e-6 && mean[1] == 0.5 && mean[2] == 0.,
            "{mean:?}"
        );
        // The top left corner: columns 0–1 and rows 0–1, half of them the top row.
        let corner = color_at(&frame, [0., 0.]).unwrap();
        assert!(
            (corner[0] - 0.05).abs() < 1e-6 && (corner[2] - 0.5).abs() < 1e-6,
            "{corner:?}"
        );
        // The far edge is the last pixel's, not beyond it.
        assert!(color_at(&frame, [1., 1.]).is_some());
        let empty = crate::rendered::Rendered {
            width: 0,
            height: 0,
            pixels: vec![],
        };
        assert_eq!(color_at(&empty, [0.5, 0.5]), None);
    }

    /// A point's color is the scope frame's at it, so it moves with each frame
    /// a slider renders; it shows only for frames of the photo open, and not
    /// while Crop shows the photo uncropped.
    #[test]
    fn a_points_color_follows_the_frames() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.sample_points.add([0.25, 0.5]);
        assert!(e.sample_point_colors().is_empty(), "no frame yet");
        let recipe = e.document.edit.recipe().clone();
        let flat = |rgb: [f32; 3]| crate::rendered::Rendered {
            width: 40,
            height: 30,
            pixels: vec![rgb; 1200],
        };
        e.show_rendered(&flat([0.6, 0.4, 0.3]), recipe.clone());
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        let colors = e.sample_point_colors();
        assert_eq!(colors.len(), 1);
        assert!(near(colors[0].1, [0.6, 0.4, 0.3]), "{colors:?}");
        // The next frame, warmer, moves it.
        e.show_rendered(&flat([0.7, 0.4, 0.25]), recipe);
        assert!(near(e.sample_point_colors()[0].1, [0.7, 0.4, 0.25]));
        e.view.set_tool(Tool::Crop);
        assert!(e.sample_point_colors().is_empty());
        e.view.set_tool(Tool::None);
        // A frame of another photo is not this one's.
        e.document.set_image(crate::app::testing::blue_image());
        assert!(e.sample_point_colors().is_empty());
    }
}
