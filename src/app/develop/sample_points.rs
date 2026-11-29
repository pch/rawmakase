//! The vectorscope's sample points: one place on the photo being edited, such
//! as a cheek, and in Reference View one on the reference photo, whose colors
//! the scope marks, so skin can be watched moving toward the skin tone line, or
//! toward the reference's skin, while a slider moves.
//!
//! Each photo has one point at most, so there is nothing to manage: a click
//! puts the photo's point where it lands, moving it if it was elsewhere, and a
//! drag moves it along. One switch shows the points and places them: the
//! crosshair button beside the scope's 2× button, Sample Points in its menu, or
//! the `vectorscope_sample_points` command ([`SamplePoints::on`]). While it is
//! on and no tool is open, a click on either photo places its point instead of
//! zooming. Turning it on puts the open tool away; a tool opened while it is on
//! takes the photo's clicks again, and the scope keeps marking the points. Off
//! (the switch again, or Escape with no tool open), the points are hidden, not
//! forgotten, so turning it back on shows them where they were.
//!
//! A point's color is read from the frame its scope was measured on
//! ([`crate::app::develop::vectorscope::Measured::pixels`]), so it moves with
//! every frame the trace does, the drafts of a drag included, and lands on the
//! trace where those pixels are. It is the mean of the [`SIDE`] × [`SIDE`]
//! pixels around the point, as Photoshop's 3 by 3 Average reads them, so skin's
//! grain doesn't make it jitter. A point is placed by where it sits on its
//! photo as shown (0–1 across and down the crop), so a new crop moves it with
//! the frame rather than with what it marked.
//!
//! The edit's point belongs to the open photo; another photo starts without
//! one. The reference's belongs to the reference photo it was placed on. They
//! are a view of the photos, not part of an edit: no History step, nothing
//! saved.
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::catalog::PhotoId;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

/// The side of the square of the scope frame's pixels a point reads the mean of.
pub(in crate::app) const SIDE: u32 = 3;

/// The smallest ring a point is drawn with on the photo, in points: it is as
/// large as the pixels the point reads, or this.
const RING: f32 = 5.;

/// Whether the sample points show, and where each photo's is, as fractions
/// across and down the photo as shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct SamplePoints {
    /// The points show, and a click on a photo places its point while no tool
    /// is open.
    on: bool,
    edit: Option<[f32; 2]>,
    /// The reference's point, with the reference photo it was placed on.
    reference: Option<(PhotoId, [f32; 2])>,
}

impl SamplePoints {
    pub(in crate::app) fn on(&self) -> bool {
        self.on
    }
    /// The open photo's point, while the points show.
    pub(in crate::app) fn edit(&self) -> Option<[f32; 2]> {
        self.edit.filter(|_| self.on)
    }
    /// The point on reference `photo`, while the points show; none for another
    /// photo than the one it was placed on.
    pub(in crate::app) fn reference(&self, photo: Option<PhotoId>) -> Option<[f32; 2]> {
        let (on, at) = self.reference.filter(|_| self.on)?;
        (Some(on) == photo).then_some(at)
    }
    fn place_edit(&mut self, at: [f32; 2]) {
        self.edit = Some(clamped(at));
    }
    fn place_reference(&mut self, photo: PhotoId, at: [f32; 2]) {
        self.reference = Some((photo, clamped(at)));
    }
    /// Points `on` or not, placed at `edit` and on `reference`: for tests and
    /// shots, which click nothing.
    #[cfg(test)]
    pub(in crate::app) fn placed(
        on: bool,
        edit: Option<[f32; 2]>,
        reference: Option<(PhotoId, [f32; 2])>,
    ) -> Self {
        Self {
            on,
            edit,
            reference,
        }
    }
    /// Another photo opens: the edit's point marked a place on this one. The
    /// switch and the reference's point stay.
    pub(in crate::app) fn clear_document(&mut self) {
        self.edit = None;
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
pub(in crate::app) fn on_photo(pos: Pos2, rect: Rect) -> [f32; 2] {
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

/// Where a press on the photo drawn at `rect`, within `clip`, puts its point:
/// where the pointer is while the primary button is held down on it, from the
/// press on, so a drag moves the point along. `None` for a press elsewhere.
fn pressed_at(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: Rect,
    clip: Rect,
) -> Option<[f32; 2]> {
    let origin = ui.input(|i| i.pointer.press_origin())?;
    let down = ui.input(|i| i.pointer.primary_down()) && response.is_pointer_button_down_on();
    if !down || !rect.intersect(clip).contains(origin) {
        return None;
    }
    let pos = response.interact_pointer_pos()?;
    Some(on_photo(pos, rect))
}

/// A photo the points are placed on: where it is drawn, and the pane it is
/// clipped to.
#[derive(Clone, Copy)]
pub(in crate::app) struct Shown {
    pub(in crate::app) photo: Rect,
    pub(in crate::app) clip: Rect,
}

impl Editor {
    /// A click on a photo places its point now: the points show, Develop's
    /// scope is there to mark them, no tool is open and the photo being edited
    /// is shown, not Before.
    pub(in crate::app) fn places_sample_points(&self) -> bool {
        self.view.sample_points.on
            && self.view.vectorscope.shown
            && self.module == crate::app::Module::Develop
            && self.view.is(Tool::None)
            && !self.view.compare.shows_before()
            && !self.view.compare.before_only()
    }

    /// Shows the sample points, putting the open tool away so a click on the
    /// photo places one, or hides them.
    pub(in crate::app) fn toggle_sample_points(&mut self) {
        let points = &mut self.view.sample_points;
        points.on = !points.on;
        if points.on {
            self.put_tool_away_for_sample_points();
        }
    }

    /// Closes the open tool, so a click on the photo places a sample point.
    fn put_tool_away_for_sample_points(&mut self) {
        if self.view.is(Tool::Mask) {
            self.close_masking();
        } else {
            self.view.set_tool(Tool::None);
        }
    }

    /// The `vectorscope_sample_points` command: shows the sample points, and
    /// the scope first if it is hidden, as the points mark nothing without it;
    /// or hides the points. Points already on but hidden with the scope show
    /// again with it, the open tool put away as on turning them on.
    pub(in crate::app) fn sample_points_command(&mut self) {
        if !self.view.vectorscope.shown {
            self.toggle_vectorscope();
            if self.view.sample_points.on {
                self.put_tool_away_for_sample_points();
                return;
            }
        }
        self.toggle_sample_points();
    }

    /// The sample points on the photos, while [`Self::places_sample_points`]:
    /// a press on the photo being edited (`edit`) or on the reference
    /// (`reference`) puts that photo's point there, a drag moves it along, and
    /// each point is drawn as a ring. Returns whether the points own the
    /// photos' clicks and drags, so the viewport neither pans nor zooms with
    /// them. Holding Space pans instead, as for the tools.
    pub(in crate::app) fn sample_points_ui(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        edit: Option<Shown>,
        reference: Option<Shown>,
    ) -> bool {
        if !self.places_sample_points() || ui.input(|i| i.key_down(egui::Key::Space)) {
            return false;
        }
        let reference = reference.zip(self.reference.photo);
        if let Some(edit) = edit
            && let Some(at) = pressed_at(ui, response, edit.photo, edit.clip)
        {
            self.view.sample_points.place_edit(at);
        }
        if let Some((shown, photo)) = reference
            && let Some(at) = pressed_at(ui, response, shown.photo, shown.clip)
        {
            self.view.sample_points.place_reference(photo, at);
        }
        let points = self.view.sample_points;
        let marks = [
            edit.zip(points.edit()),
            reference.and_then(|(shown, photo)| Some((shown, points.reference(Some(photo))?))),
        ];
        for (shown, at) in marks.into_iter().flatten() {
            ring(ui, shown, at);
        }
        let over_a_photo = response.hover_pos().is_some_and(|pos| {
            [edit, reference.map(|(shown, _)| shown)]
                .into_iter()
                .flatten()
                .any(|s| s.photo.intersect(s.clip).contains(pos))
        });
        if over_a_photo {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        true
    }
}

/// A point's mark on `shown`'s photo: a white ring with a dark edge, readable
/// on any photo, as wide as the pixels the point reads, open in the middle so
/// the color it marks shows, with short ticks out from it to find it by.
fn ring(ui: &egui::Ui, shown: Shown, at: [f32; 2]) {
    // The scope's frame is `EDGE` pixels along the photo's long edge.
    let photo = shown.photo;
    let pixel = photo.width().max(photo.height()) / crate::app::develop::vectorscope::EDGE as f32;
    let radius = (pixel * SIDE as f32 / 2.).max(RING);
    let at = on_screen(at, photo);
    let painter = ui.painter().with_clip_rect(shown.clip);
    let dark = Color32::from_black_alpha(140);
    let light = Color32::from_white_alpha(235);
    let tick = radius * 0.6 + 2.;
    let ticks = [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y]
        .map(|axis| [at + axis * (radius + 1.), at + axis * (radius + 1. + tick)]);
    for (width, ink) in [(2.5, dark), (1., light)] {
        painter.circle_stroke(at, radius, Stroke::new(width, ink));
        for segment in ticks {
            painter.line_segment(segment, Stroke::new(width, ink));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each photo has one point: placing another moves it, off the photo it
    /// stays at the edge, and another photo opening leaves the reference's.
    /// Hidden, the points are kept for when they show again; the reference's
    /// is only that photo's.
    #[test]
    fn each_photo_has_one_point() {
        let mut points = SamplePoints {
            on: true,
            ..Default::default()
        };
        let reference = PhotoId(4);
        points.place_edit([0.2, 0.3]);
        points.place_edit([0.6, 0.7]);
        assert_eq!(points.edit(), Some([0.6, 0.7]));
        points.place_edit([1.4, -0.1]);
        assert_eq!(points.edit(), Some([1., 0.]));
        points.place_reference(reference, [0.5, 0.5]);
        assert_eq!(points.reference(Some(reference)), Some([0.5, 0.5]));
        assert_eq!(
            points.reference(Some(PhotoId(5))),
            None,
            "another reference"
        );
        assert_eq!(points.reference(None), None);
        points.on = false;
        assert_eq!(
            (points.edit(), points.reference(Some(reference))),
            (None, None)
        );
        points.on = true;
        assert_eq!(points.edit(), Some([1., 0.]), "kept while hidden");
        points.clear_document();
        assert_eq!(points.edit(), None);
        assert_eq!(points.reference(Some(reference)), Some([0.5, 0.5]));
        assert!(points.on());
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

    /// Turning the points on puts the open tool away, so the next click places
    /// one; the command shows the scope first if it is hidden, and again hides
    /// the points but leaves the scope.
    #[test]
    fn turning_the_points_on_puts_the_tool_away() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = crate::app::Module::Develop;
        assert!(!e.view.vectorscope.shown);
        e.view.set_tool(Tool::Remove);
        e.sample_points_command();
        assert!(e.view.vectorscope.shown && e.view.sample_points.on());
        assert!(e.view.is(Tool::None) && e.places_sample_points());
        // Another tool takes the clicks back; the points still show.
        e.view.set_tool(Tool::Remove);
        assert!(!e.places_sample_points() && e.view.sample_points.on());
        e.sample_points_command();
        assert!(e.view.vectorscope.shown && !e.view.sample_points.on());
        // Hidden with the scope, they place nothing until it shows again.
        e.view.set_tool(Tool::None);
        e.toggle_sample_points();
        e.toggle_vectorscope();
        assert!(e.view.sample_points.on() && !e.places_sample_points());
        // The command shows them again with the scope, putting the tool away.
        e.view.set_tool(Tool::Remove);
        e.sample_points_command();
        assert!(e.view.vectorscope.shown && e.view.sample_points.on());
        assert!(e.view.is(Tool::None) && e.places_sample_points());
    }
}
