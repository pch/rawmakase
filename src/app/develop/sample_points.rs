//! The vectorscope's sample points: places on the photo being edited, such as
//! a cheek, and in Reference View on the reference photo, whose colors the
//! scope marks, so skin can be watched moving toward the skin tone line, or
//! toward the reference's skin, while a slider moves.
//!
//! A click puts a photo's one point where it lands, clearing any others it
//! had, so a single point needs no managing; a drag moves it along. Shift-click
//! adds another point instead, up to [`MOST`] on each photo, so the range of a
//! face's skin can be watched at once. The points are not numbered, as skin's
//! crowd together where numbers would only collide. Instead, while a point's
//! cross in the scope is hovered, the other points' rings on the photos and
//! ticks under the histogram fade back, so the one left at full strength
//! shows which is which ([`SamplePoints::faded`]). Hovering or dragging a ring
//! on the photo fades nothing: the pointer is on that ring, and the scope's
//! own pointer ring and the histogram's pointer dot already land on its cross
//! and tick. Fading for the photo too made every other point drop back the
//! moment a click placed one, as the pointer was then over it.
//!
//! A press on a point already there, with or without Shift, drags that point
//! and leaves the others, and Option-click (Alt-click) removes it. One
//! switch shows the points and places them: the crosshair button beside the
//! scope's 2× button, Sample Points in its menu, or the
//! `vectorscope_sample_points` command ([`SamplePoints::on`]). While it is on
//! and no tool is open, a click on either photo places a point instead of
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
//! The edit's points belong to the open photo; another photo starts without
//! any. The reference's belong to the reference photo they were placed on.
//! They are a view of the photos, not part of an edit: no History step,
//! nothing saved.
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::ui::design::space;
use crate::catalog::PhotoId;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

/// The side of the square of the scope frame's pixels a point reads the mean of.
pub(in crate::app) const SIDE: u32 = 3;

/// The most points a photo can have: enough for a face's range of skin, few
/// enough that their crosses stay readable in the scope.
pub(in crate::app) const MOST: usize = 9;

/// How strongly the other points' rings and ticks are drawn while a point's
/// cross is hovered in the scope: faint enough that its ring stands alone, but
/// still there to show where the rest are.
pub(in crate::app) const FADED: f32 = 0.45;

/// The smallest ring a point is drawn with on the photo, in points: it is as
/// large as the pixels the point reads, or this.
const RING: f32 = 5.;

/// Which photo's points: the one being edited, or the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Photo {
    Edit,
    Reference,
}

impl Photo {
    fn of(reference: bool) -> Self {
        if reference {
            Self::Reference
        } else {
            Self::Edit
        }
    }
}

/// What a press on a photo does to its points, by the modifiers held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// No modifier: drag the point pressed on, or else replace the photo's
    /// points with one where the press lands.
    Place,
    /// Shift: drag the point pressed on, or else add one.
    Add,
    /// Option (Alt): remove the point pressed on.
    Remove,
}

impl Press {
    fn of(modifiers: egui::Modifiers) -> Self {
        if modifiers.alt {
            Self::Remove
        } else if modifiers.shift {
            Self::Add
        } else {
            Self::Place
        }
    }
}

/// The point a press is dragging: on which photo, which one, and how far it
/// sat from the press (as fractions of the photo), so grabbing a point doesn't
/// make it jump to the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    photo: Photo,
    index: usize,
    offset: [f32; 2],
}

/// Whether the sample points show, and where each photo's are, as fractions
/// across and down the photo as shown, in the order placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct SamplePoints {
    /// The points show, and a click on a photo places its point while no tool
    /// is open.
    on: bool,
    edit: Vec<[f32; 2]>,
    /// The reference's points, with the reference photo they were placed on.
    reference: Option<(PhotoId, Vec<[f32; 2]>)>,
    held: Option<Held>,
    /// The point under the pointer on the photo, or held by a drag, and the
    /// one whose cross is hovered in the scope: either focuses its point,
    /// fading the rest. Each is written by its own view every frame, so
    /// neither clears the other's.
    on_photo: Option<(Photo, usize)>,
    on_scope: Option<(Photo, usize)>,
}

impl SamplePoints {
    pub(in crate::app) fn on(&self) -> bool {
        self.on
    }
    /// The open photo's points, while the points show.
    pub(in crate::app) fn edit(&self) -> &[[f32; 2]] {
        if self.on { &self.edit } else { &[] }
    }
    /// The points on reference `photo`, while the points show; none for
    /// another photo than the one they were placed on.
    pub(in crate::app) fn reference(&self, photo: Option<PhotoId>) -> &[[f32; 2]] {
        match &self.reference {
            Some((on, points)) if self.on && Some(*on) == photo => points,
            _ => &[],
        }
    }
    /// Whether the `reference`'s point `index`, or with `false` the edit's,
    /// is focused: hovered on the photo or held by a drag there, or hovered in
    /// the scope. Its marks are drawn over the others'.
    pub(in crate::app) fn focused(&self, reference: bool, index: usize) -> bool {
        let focus = self.on_photo.or(self.on_scope).filter(|_| self.on);
        focus == Some((Photo::of(reference), index))
    }
    /// Whether the point's ring on the photo and its tick under the histogram
    /// are faded back, to [`FADED`]: another point's cross is hovered in the
    /// scope. A point hovered or dragged on the photo fades none, as the
    /// pointer is on its ring, and the scope's pointer ring and the
    /// histogram's pointer dot mark its color.
    pub(in crate::app) fn faded(&self, reference: bool, index: usize) -> bool {
        let hovered = self.on_scope.filter(|_| self.on);
        hovered.is_some_and(|hovered| hovered != (Photo::of(reference), index))
    }
    /// The point whose cross the scope has under the pointer, if any: the
    /// `reference`'s or the edit's, and which. Returns whether that changed
    /// the focus, which the scope's crosses were drawn with before this.
    pub(in crate::app) fn hover_in_scope(&mut self, point: Option<(bool, usize)>) -> bool {
        let was = self.on_scope;
        self.on_scope = point.map(|(reference, index)| (Photo::of(reference), index));
        self.on_scope != was
    }
    /// No point is under the pointer on the photos or held by a drag there,
    /// as while a tool or the hand has the pointer.
    fn let_go(&mut self) {
        self.held = None;
        self.on_photo = None;
    }
    fn of(&self, photo: Photo, reference: Option<PhotoId>) -> &[[f32; 2]] {
        match photo {
            Photo::Edit => self.edit(),
            Photo::Reference => self.reference(reference),
        }
    }
    /// `photo`'s points to change, the reference's started afresh on another
    /// reference photo than they were placed on.
    fn of_mut(&mut self, photo: Photo, reference: Option<PhotoId>) -> Option<&mut Vec<[f32; 2]>> {
        match photo {
            Photo::Edit => Some(&mut self.edit),
            Photo::Reference => {
                let reference = reference?;
                if self
                    .reference
                    .as_ref()
                    .is_none_or(|(on, _)| *on != reference)
                {
                    self.reference = Some((reference, Vec::new()));
                }
                self.reference.as_mut().map(|(_, points)| points)
            }
        }
    }
    /// A press `at` a place on `photo` (fractions across and down it), on its
    /// point `hit` if it landed on one, does what `press` does there, and
    /// holds the point it leaves under the pointer for [`Self::drag`].
    fn press(
        &mut self,
        photo: Photo,
        reference: Option<PhotoId>,
        at: [f32; 2],
        hit: Option<usize>,
        press: Press,
    ) {
        self.held = None;
        if press == Press::Remove && hit.is_none() {
            return;
        }
        let Some(points) = self.of_mut(photo, reference) else {
            return;
        };
        let at = clamped(at);
        let held = match (press, hit) {
            (Press::Remove, Some(index)) => {
                points.remove(index);
                None
            }
            (_, Some(index)) => {
                let [u, v] = points[index];
                Some((index, [u - at[0], v - at[1]]))
            }
            (Press::Add, None) if points.len() >= MOST => None,
            (Press::Add, None) => {
                points.push(at);
                Some((points.len() - 1, [0.; 2]))
            }
            (_, None) => {
                points.clear();
                points.push(at);
                Some((0, [0.; 2]))
            }
        };
        self.held = held.map(|(index, offset)| Held {
            photo,
            index,
            offset,
        });
    }
    /// Moves the point a press on `photo` holds with the pointer, now `at`.
    fn drag(&mut self, photo: Photo, reference: Option<PhotoId>, at: [f32; 2]) {
        let Some(held) = self.held.filter(|h| h.photo == photo) else {
            return;
        };
        let at = clamped([at[0] + held.offset[0], at[1] + held.offset[1]]);
        if let Some(point) = self
            .of_mut(photo, reference)
            .and_then(|points| points.get_mut(held.index))
        {
            *point = at;
        }
    }
    /// Points `on` or not, placed at `edit` and on `reference`: for tests and
    /// shots, which click nothing.
    #[cfg(test)]
    pub(in crate::app) fn placed(
        on: bool,
        edit: &[[f32; 2]],
        reference: Option<(PhotoId, &[[f32; 2]])>,
    ) -> Self {
        Self {
            on,
            edit: edit.to_vec(),
            reference: reference.map(|(photo, points)| (photo, points.to_vec())),
            ..Default::default()
        }
    }
    /// Another photo opens: the edit's points marked places on this one. The
    /// switch and the reference's points stay. Neither view's focus does: a
    /// focused edit point is gone, and each view finds its focus again as it
    /// draws.
    pub(in crate::app) fn clear_document(&mut self) {
        self.edit.clear();
        if self.held.is_some_and(|h| h.photo == Photo::Edit) {
            self.held = None;
        }
        self.on_photo = None;
        self.on_scope = None;
    }
}

/// The name a point goes by for assistive technology, which can't hover to
/// tell points apart: "Sample" or "Reference" alone, or with its place in
/// the order placed among `count` when there are more than one.
pub(in crate::app) fn point_name(reference: bool, index: usize, count: usize) -> String {
    let name = if reference { "Reference" } else { "Sample" };
    if count > 1 {
        format!("{name} {}", index + 1)
    } else {
        name.to_owned()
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

/// Each of `points`' colors read from `frame`, in order; none if the frame
/// is empty, so each color stays at its point's index.
pub(in crate::app) fn colors_at(
    frame: &crate::rendered::Rendered,
    points: &[[f32; 2]],
) -> Vec<[f32; 3]> {
    points
        .iter()
        .map(|&at| color_at(frame, at))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// The radius of a point's ring on the photo drawn at `photo`, in points.
fn ring_radius(photo: Rect) -> f32 {
    // The scope's frame is `EDGE` pixels along the photo's long edge.
    let pixel = photo.width().max(photo.height()) / crate::app::develop::vectorscope::EDGE as f32;
    (pixel * SIDE as f32 / 2.).max(RING)
}

/// Which of `points` on the photo drawn at `photo` the screen position `pos`
/// is on, within its ring and a little beyond: the nearest one.
fn hit(points: &[[f32; 2]], photo: Rect, pos: Pos2) -> Option<usize> {
    let reach = ring_radius(photo) + space::XS;
    points
        .iter()
        .map(|&at| on_screen(at, photo).distance(pos))
        .enumerate()
        .filter(|&(_, d)| d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Where a press begun on the photo `shown` this frame lies, on screen.
/// `None` for a press elsewhere, or no press.
fn pressed_on(ui: &egui::Ui, response: &egui::Response, shown: Shown) -> Option<Pos2> {
    let origin = ui.input(|i| i.pointer.press_origin())?;
    let pressed = ui.input(|i| i.pointer.primary_pressed()) && response.is_pointer_button_down_on();
    (pressed && shown.photo.intersect(shown.clip).contains(origin)).then_some(origin)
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
    /// (`reference`), each with the response of the view it is drawn in,
    /// places, adds, drags or removes that photo's points (see
    /// the module's notes), and each point is drawn as a ring, faded back
    /// while another's cross is hovered in the scope
    /// ([`SamplePoints::faded`]). Returns whether the points own the
    /// photos' clicks and drags, so the viewport neither pans nor zooms with
    /// them. Holding Space pans instead, as for the tools.
    pub(in crate::app) fn sample_points_ui(
        &mut self,
        ui: &egui::Ui,
        edit: Option<(&egui::Response, Shown)>,
        reference: Option<(&egui::Response, Shown)>,
    ) -> bool {
        let was = self.view.sample_points.on_photo;
        let owned = self.sample_points_on_photos(ui, edit, reference);
        refocused(ui, was, self.view.sample_points.on_photo);
        owned
    }

    /// No sample point is hovered or held on the photos while the open tool
    /// has the pointer there ([`Editor::tool_overlay`]), so none stays
    /// focused.
    pub(in crate::app) fn sample_points_let_go(&mut self, ui: &egui::Ui) {
        let was = self.view.sample_points.on_photo;
        self.view.sample_points.let_go();
        refocused(ui, was, self.view.sample_points.on_photo);
    }

    /// The work of [`Self::sample_points_ui`], which asks for the scopes to
    /// be drawn again when it changes the focus.
    fn sample_points_on_photos(
        &mut self,
        ui: &egui::Ui,
        edit: Option<(&egui::Response, Shown)>,
        reference: Option<(&egui::Response, Shown)>,
    ) -> bool {
        if !self.places_sample_points() || ui.input(|i| i.key_down(egui::Key::Space)) {
            self.view.sample_points.let_go();
            return false;
        }
        let down = ui.input(|i| i.pointer.primary_down());
        if !down {
            self.view.sample_points.held = None;
        }
        self.view.sample_points.on_photo = None;
        let photo = self.reference.photo;
        let photos = [
            edit.map(|(response, shown)| (Photo::Edit, response, shown)),
            reference
                .filter(|_| photo.is_some())
                .map(|(response, shown)| (Photo::Reference, response, shown)),
        ];
        let press = Press::of(ui.input(|i| i.modifiers));
        let points = &mut self.view.sample_points;
        for (which, response, shown) in photos.into_iter().flatten() {
            if let Some(pos) = pressed_on(ui, response, shown) {
                let on = hit(points.of(which, photo), shown.photo, pos);
                points.press(which, photo, on_photo(pos, shown.photo), on, press);
            } else if down
                && response.is_pointer_button_down_on()
                && let Some(pos) = response.interact_pointer_pos()
            {
                points.drag(which, photo, on_photo(pos, shown.photo));
            }
        }
        let points = &mut self.view.sample_points;
        let mut over_a_point = false;
        for (which, response, shown) in photos.into_iter().flatten() {
            let under = (response.hover_pos())
                .filter(|&pos| shown.clip.contains(pos))
                .and_then(|pos| hit(points.of(which, photo), shown.photo, pos));
            if let Some(index) = under {
                over_a_point = true;
                points.on_photo = Some((which, index));
            }
        }
        if let Some(held) = points.held {
            points.on_photo = Some((held.photo, held.index));
        }
        let points = &self.view.sample_points;
        for (which, _, shown) in photos.into_iter().flatten() {
            let reference = which == Photo::Reference;
            let mut rings: Vec<_> = (points.of(which, photo).iter().enumerate())
                .map(|(index, &at)| {
                    let focused = points.focused(reference, index);
                    (at, focused, points.faded(reference, index))
                })
                .collect();
            // The focused one last, over any it overlaps.
            rings.sort_by_key(|&(_, focused, _)| focused);
            for (at, _, faded) in rings {
                ring(ui, shown, at, if faded { FADED } else { 1. });
            }
        }
        let over_a_photo = photos.into_iter().flatten().any(|(_, response, s)| {
            (response.hover_pos()).is_some_and(|pos| s.photo.intersect(s.clip).contains(pos))
        });
        let cursor = if points.held.is_some() {
            Some(egui::CursorIcon::Grabbing)
        } else if over_a_point {
            Some(egui::CursorIcon::Grab)
        } else {
            over_a_photo.then_some(egui::CursorIcon::Crosshair)
        };
        if let Some(cursor) = cursor {
            ui.ctx().set_cursor_icon(cursor);
        }
        true
    }
}

/// The scope and the histogram, drawn before the photos, marked the points
/// with the focus `was` on the photos; if it is `now` instead, they are drawn
/// again, as the pointer may have come to rest.
fn refocused(ui: &egui::Ui, was: Option<(Photo, usize)>, now: Option<(Photo, usize)>) {
    if was != now {
        ui.ctx().request_repaint();
    }
}

/// A point's mark on `shown`'s photo: a white ring with a dark edge, readable
/// on any photo, as wide as the pixels the point reads, open in the middle so
/// the color it marks shows, with short ticks out from it to find it by.
/// Drawn at `strength` opacity.
fn ring(ui: &egui::Ui, shown: Shown, at: [f32; 2], strength: f32) {
    let radius = ring_radius(shown.photo);
    let at = on_screen(at, shown.photo);
    // Clipped to the photo's own pane: the reference's sits in its panel,
    // outside the viewport's clip.
    let painter = egui::Painter::new(ui.ctx().clone(), ui.layer_id(), shown.clip);
    let dark = Color32::from_black_alpha(140).gamma_multiply(strength);
    let light = Color32::from_white_alpha(235).gamma_multiply(strength);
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

    /// A plain press replaces a photo's points with one, off the photo at
    /// its edge; another photo opening leaves the reference's. Hidden, the
    /// points are kept for when they show again; the reference's are only that
    /// photo's.
    #[test]
    fn a_plain_press_leaves_one_point() {
        let mut points = SamplePoints {
            on: true,
            ..Default::default()
        };
        let reference = Some(PhotoId(4));
        points.press(Photo::Edit, None, [0.2, 0.3], None, Press::Add);
        points.press(Photo::Edit, None, [0.4, 0.3], None, Press::Add);
        points.press(Photo::Edit, None, [0.6, 0.7], None, Press::Place);
        assert_eq!(points.edit(), [[0.6, 0.7]], "the others cleared");
        points.press(Photo::Edit, None, [1.4, -0.1], None, Press::Place);
        assert_eq!(points.edit(), [[1., 0.]]);
        points.press(Photo::Reference, reference, [0.5, 0.5], None, Press::Place);
        assert_eq!(points.reference(reference), [[0.5, 0.5]]);
        assert!(
            points.reference(Some(PhotoId(5))).is_empty(),
            "another reference"
        );
        assert!(points.reference(None).is_empty());
        points.on = false;
        assert!(points.edit().is_empty() && points.reference(reference).is_empty());
        points.on = true;
        assert_eq!(points.edit(), [[1., 0.]], "kept while hidden");
        points.clear_document();
        assert!(points.edit().is_empty());
        assert_eq!(points.reference(reference), [[0.5, 0.5]]);
        assert!(points.on());
    }

    /// Shift adds points in order, up to [`MOST`]; a press on one, Shift or
    /// not, drags it by where it was grabbed and leaves the others; Option
    /// removes it, the later ones moving down. Points added on another
    /// reference photo start its own.
    #[test]
    fn shift_adds_points_a_press_on_one_drags_it_and_option_removes_it() {
        let mut points = SamplePoints {
            on: true,
            ..Default::default()
        };
        for i in 0..MOST + 2 {
            points.press(Photo::Edit, None, [i as f32 / 20., 0.5], None, Press::Add);
        }
        assert_eq!(points.edit().len(), MOST, "no more than {MOST}");
        assert_eq!(points.held, None, "nothing held past the last");
        points.held = None;
        points.press(Photo::Edit, None, [0.11, 0.52], Some(2), Press::Place);
        points.drag(Photo::Edit, None, [0.31, 0.72]);
        assert!(
            (points.edit()[2][0] - 0.3).abs() < 1e-6 && (points.edit()[2][1] - 0.7).abs() < 1e-6,
            "moved by the drag, not to the press: {:?}",
            points.edit()[2]
        );
        assert_eq!(points.edit().len(), MOST, "the others kept");
        points.drag(Photo::Reference, Some(PhotoId(4)), [0.9, 0.9]);
        assert!(
            (points.edit()[2][0] - 0.3).abs() < 1e-6,
            "not the other photo's drag"
        );
        points.held = None;
        points.press(Photo::Edit, None, [0.05, 0.5], Some(1), Press::Remove);
        assert_eq!(points.edit().len(), MOST - 1);
        assert!(
            (points.edit()[1][0] - 0.3).abs() < 1e-6,
            "the third is second now"
        );
        assert_eq!(points.held, None, "a removal holds nothing");
        let edit = points.edit().to_vec();
        points.press(Photo::Edit, None, [0.95, 0.95], None, Press::Remove);
        assert_eq!(points.edit(), edit, "Option off a point does nothing");

        let (first, second) = (Some(PhotoId(4)), Some(PhotoId(5)));
        points.press(Photo::Reference, first, [0.1, 0.1], None, Press::Add);
        points.press(Photo::Reference, first, [0.2, 0.2], None, Press::Add);
        points.press(Photo::Reference, second, [0.3, 0.3], None, Press::Remove);
        assert_eq!(points.reference(first).len(), 2, "a miss leaves them");
        points.press(Photo::Reference, second, [0.3, 0.3], None, Press::Add);
        assert_eq!(points.reference(second), [[0.3, 0.3]]);
        assert!(points.reference(first).is_empty());
        assert_eq!(points.edit(), edit, "the edit's untouched");
    }

    /// A press is on the nearest point whose ring, or a little beyond it, it
    /// lands within; elsewhere it is on none.
    #[test]
    fn a_press_is_on_the_nearest_point_near_enough() {
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let points = [[0.5, 0.5], [0.55, 0.5]];
        let at = |u: f32, v: f32| on_screen([u, v], photo);
        assert_eq!(hit(&points, photo, at(0.5, 0.5)), Some(0));
        assert_eq!(hit(&points, photo, at(0.54, 0.5)), Some(1));
        let reach = ring_radius(photo) + space::XS;
        assert_eq!(
            hit(&points, photo, at(0.5, 0.5) - Vec2::X * (reach - 0.5)),
            Some(0)
        );
        assert_eq!(
            hit(&points, photo, at(0.5, 0.5) - Vec2::X * (reach + 0.5)),
            None
        );
        assert_eq!(hit(&[], photo, at(0.5, 0.5)), None);
    }

    /// While a point is hovered on the photo, held by a drag there or
    /// hovered in the scope, it alone is focused; with none hovered, or the
    /// points hidden, none is.
    #[test]
    fn a_point_hovered_in_either_view_is_focused_alone() {
        let mut points = SamplePoints::placed(true, &[[0.2, 0.2], [0.4, 0.4]], None);
        points.reference = Some((PhotoId(4), vec![[0.5, 0.5]]));
        let focused =
            |p: &SamplePoints| [p.focused(false, 0), p.focused(false, 1), p.focused(true, 0)];
        assert_eq!(focused(&points), [false; 3]);
        points.on_photo = Some((Photo::Edit, 1));
        assert_eq!(focused(&points), [false, true, false]);
        points.on_photo = None;
        assert!(points.hover_in_scope(Some((true, 0))), "the focus changed");
        assert_eq!(focused(&points), [false, false, true]);
        assert!(!points.hover_in_scope(Some((true, 0))), "and stayed");
        assert!(points.hover_in_scope(None));
        assert_eq!(focused(&points), [false; 3]);
        points.on_photo = Some((Photo::Edit, 0));
        points.on = false;
        assert_eq!(focused(&points), [false; 3], "hidden");
    }

    /// A point's cross hovered in the scope fades the other points back, on
    /// either photo, and not itself; a point hovered or held on the photo
    /// fades none, nor does anything while the points are hidden.
    #[test]
    fn only_a_point_hovered_in_the_scope_fades_the_others() {
        let mut points = SamplePoints::placed(true, &[[0.2, 0.2], [0.4, 0.4]], None);
        points.reference = Some((PhotoId(4), vec![[0.5, 0.5]]));
        let faded = |p: &SamplePoints| [p.faded(false, 0), p.faded(false, 1), p.faded(true, 0)];
        points.on_photo = Some((Photo::Edit, 1));
        assert_eq!(faded(&points), [false; 3], "on the photo");
        points.on_photo = None;
        points.hover_in_scope(Some((true, 0)));
        assert_eq!(faded(&points), [true, true, false]);
        points.hover_in_scope(None);
        assert_eq!(faded(&points), [false; 3], "let go");
        points.hover_in_scope(Some((false, 1)));
        points.on = false;
        assert_eq!(faded(&points), [false; 3], "hidden");
    }

    /// For assistive technology, a point goes by its photo's name alone, or
    /// with its place among several.
    #[test]
    fn a_point_is_named_by_its_place_among_several() {
        assert_eq!(point_name(false, 0, 1), "Sample");
        assert_eq!(point_name(true, 0, 1), "Reference");
        assert_eq!(point_name(false, 2, 3), "Sample 3");
        assert_eq!(point_name(true, 0, 2), "Reference 1");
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
