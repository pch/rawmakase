//! Viewer input: what the user points at on the photo before a request runs,
//! collected here and sent as [`ViewerInput`].
//!
//! The `prompt` kind serves mask generators whose parts are picked with
//! clicks and boxes (Object's among them), and commands that take it
//! (`super::command_input`). One collector holds one prompt; picking parts
//! keeps one per part and reads gestures through [`Collector::gesture`]
//! without collecting them. Within one prompt:
//!
//! - a click adds a positive point, an Alt-click a negative one;
//! - a drag draws a box, and a new box starts over, clearing the clicks;
//! - a negative first click, with no box yet, first takes the extent its
//!   caller gives as the box, if it gives one, since a negative point means
//!   nothing without something to be negative about;
//! - at most [`MAX_CLICKS`] clicks are kept;
//! - a drag under 0.2% of the photo on either side is not a box. The minimum is
//!   the gesture's alone: a box taken from a raster's extent may be thinner.
//!
//! Commands that take `point`, `points` or `box` collect them here too: plain
//! clicks ([`Collector::add`]) or one dragged box ([`Collector::drag`]).
//!
//! The caller decides when a change is sent: the mask generator's flow allows
//! one request in flight and ignores input while it runs. Coordinates are in
//! the image frame ([`crate::model::image_frame`]), normalised to [0, 1], as
//! masks and the protocol use them.
use crate::app::ui::design::text;
use eframe::egui;
use rawmakase_extensions::protocol::viewer::{Bounds, Click, MAX_CLICKS, ViewerInput};

/// The smallest dragged box, as a fraction of the photo on each side.
/// Small enough to allow zoomed-in boxes around tiny details like coat buttons.
const MIN_DRAG: f32 = 0.002;

/// The clicks and box collected so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Collector {
    /// Oldest first, at most [`MAX_CLICKS`].
    pub(in crate::app) clicks: Vec<Click>,
    /// `[x0, y0, x1, y1]`, ordered.
    pub(in crate::app) bounds: Option<[f32; 4]>,
    /// Where a drag for a box began.
    drag_from: Option<[f32; 2]>,
    /// The last pointer position seen during an active drag, kept while the
    /// pointer is briefly outside the window so the box does not vanish.
    drag_to: Option<[f32; 2]>,
}

/// What a gesture on the photo was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Gesture {
    Click { at: [f32; 2], positive: bool },
    Drag { from: [f32; 2], to: [f32; 2] },
}

impl Collector {
    /// Takes a click at `at`. A negative first click with no box takes
    /// `extent()` as the box, and is dropped when there is none. Returns
    /// whether the input changed, and so is to be sent again; a click past the
    /// cap changes nothing but is still sent, as the user asked again.
    pub(in crate::app) fn click(
        &mut self,
        at: [f32; 2],
        positive: bool,
        extent: impl FnOnce() -> Option<[f32; 4]>,
    ) -> bool {
        if !inside(at[0]) || !inside(at[1]) {
            return false;
        }
        if !positive && self.clicks.iter().all(|c| !c.positive) && self.bounds.is_none() {
            let Some(extent) = extent() else {
                return false;
            };
            self.bounds = Some(extent);
        }
        if self.clicks.len() < MAX_CLICKS {
            self.clicks.push(Click {
                x: at[0],
                y: at[1],
                positive,
            });
        }
        true
    }

    /// Adds a click at `at` as it is, for `point` and `points`, which have
    /// no box for a negative click to need. Returns whether it was added: not
    /// off the photo, nor past [`MAX_CLICKS`].
    pub(in crate::app) fn add(&mut self, at: [f32; 2], positive: bool) -> bool {
        if !inside(at[0]) || !inside(at[1]) || self.clicks.len() >= MAX_CLICKS {
            return false;
        }
        self.clicks.push(Click {
            x: at[0],
            y: at[1],
            positive,
        });
        true
    }

    /// Takes a box dragged from `a` to `b`, clamped to the photo. A box under
    /// [`MIN_DRAG`] on either side is ignored; one that isn't starts over: the
    /// clicks so far were about the previous outline. Returns whether it was
    /// taken.
    pub(in crate::app) fn drag(&mut self, a: [f32; 2], b: [f32; 2]) -> bool {
        let clamp = |v: f32| v.clamp(0., 1.);
        let bounds = [
            clamp(a[0].min(b[0])),
            clamp(a[1].min(b[1])),
            clamp(a[0].max(b[0])),
            clamp(a[1].max(b[1])),
        ];
        if !(bounds[2] - bounds[0] >= MIN_DRAG && bounds[3] - bounds[1] >= MIN_DRAG) {
            return false;
        }
        self.clicks.clear();
        self.bounds = Some(bounds);
        true
    }

    /// Clears the in-progress box, keeping the completed prompts.
    pub(in crate::app) fn cancel_drag(&mut self) {
        self.drag_from = None;
        self.drag_to = None;
    }

    /// The input as a request carries it: `prompt`, with the box when there
    /// is one.
    pub(in crate::app) fn input(&self) -> ViewerInput {
        ViewerInput::Prompt {
            clicks: self.clicks.clone(),
            bounds: self
                .bounds
                .map(|[x0, y0, x1, y1]| Bounds { x0, y0, x1, y1 }),
        }
    }

    /// Reads the pointer over the photo and draws the clicks and box. With
    /// `busy`, gestures are ignored rather than queued, and the cursor says
    /// so; without `drags`, a drag is no gesture and draws no box. `clip` is
    /// the viewport pane, so a box dragged past the photo's edge stays visible
    /// over the backdrop while clamping to the photo on release. Returns the
    /// gesture made this frame, if any.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        clip: egui::Rect,
        busy: bool,
        drags: bool,
        to_screen: &dyn Fn([f32; 2]) -> egui::Pos2,
        to_image: &dyn Fn(egui::Pos2) -> [f32; 2],
    ) -> Option<Gesture> {
        let gesture = self.gesture(
            ui,
            response,
            busy,
            drags,
            egui::CursorIcon::Crosshair,
            to_image,
        );
        self.draw(ui, response, clip, false, to_screen);
        gesture
    }

    /// Reads the pointer over the photo, as [`Self::overlay`] does, without
    /// drawing the clicks and box: for aiming that draws several prompts and
    /// reads the pointer once. Sets the cursor (`idle_cursor` while hovering,
    /// [`egui::CursorIcon::Crosshair`] while dragging a box, and
    /// [`egui::CursorIcon::Progress`] while `busy`); returns the gesture made
    /// this frame, if any.
    pub(in crate::app) fn gesture(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        busy: bool,
        drags: bool,
        idle_cursor: egui::CursorIcon,
        to_image: &dyn Fn(egui::Pos2) -> [f32; 2],
    ) -> Option<Gesture> {
        let mut gesture = None;
        if busy {
            self.cancel_drag();
        } else {
            if drags
                && response.drag_started()
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let from = to_image(origin);
                self.drag_from = Some(from);
                self.drag_to = response.interact_pointer_pos().map(to_image).or(Some(from));
            }
            if response.dragged()
                && self.drag_from.is_some()
                && let Some(pos) = response.interact_pointer_pos()
            {
                self.drag_to = Some(to_image(pos));
            }
            if response.drag_stopped() {
                let from = self.drag_from.take();
                self.drag_to = None;
                // Only a release ends a box, not an Escape.
                let (released, pointer_present) = ui.input(|i| {
                    (
                        crate::app::ui::widgets::drag_released(i),
                        i.pointer.latest_pos().is_some(),
                    )
                });
                if released
                    && pointer_present
                    && let (Some(from), Some(pos)) = (from, response.interact_pointer_pos())
                {
                    gesture = Some(Gesture::Drag {
                        from,
                        to: to_image(pos),
                    });
                }
            } else if !response.dragged() {
                self.drag_from = None;
                self.drag_to = None;
            }
            if response.clicked()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let alt = ui.input(|i| i.modifiers.alt);
                gesture = Some(Gesture::Click {
                    at: to_image(pos),
                    positive: !alt,
                });
            }
        }
        let dragging = self.drag_from.is_some() && response.dragged();
        if response.hovered() || dragging {
            ui.ctx().set_cursor_icon(if busy {
                egui::CursorIcon::Progress
            } else if dragging {
                egui::CursorIcon::Crosshair
            } else {
                idle_cursor
            });
        }
        gesture
    }

    /// Draws the clicks and box over the photo, and the box being dragged.
    /// `clip` is the viewport pane so a drag past the photo's edge stays
    /// visible over the backdrop. When `deselect` is true, the dragged box
    /// draws in red to show it will subtract.
    pub(in crate::app) fn draw(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        clip: egui::Rect,
        deselect: bool,
        to_screen: &dyn Fn([f32; 2]) -> egui::Pos2,
    ) {
        let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        let red = egui::Color32::from_rgb(230, 90, 80);
        let green = egui::Color32::from_rgb(110, 200, 130);
        let white = egui::Stroke::new(1.5, egui::Color32::WHITE);
        if let Some(b) = self.bounds {
            let r = egui::Rect::from_two_pos(to_screen([b[0], b[1]]), to_screen([b[2], b[3]]));
            painter.rect_stroke(
                r,
                0.,
                egui::Stroke::new(1.5, green),
                egui::StrokeKind::Middle,
            );
        }
        let drag_pos = response
            .interact_pointer_pos()
            .or_else(|| self.drag_to.map(to_screen));
        if let (Some(from), Some(pos)) = (self.drag_from, drag_pos)
            && response.dragged()
        {
            let r = egui::Rect::from_two_pos(to_screen(from), pos);
            let stroke = if deselect {
                egui::Stroke::new(1.5, red)
            } else {
                white
            };
            painter.rect_stroke(r, 0., stroke, egui::StrokeKind::Middle);
        }
        for click in &self.clicks {
            let at = to_screen([click.x, click.y]);
            let color = if click.positive { green } else { red };
            painter.circle(at, 6., color, white);
            if !click.positive {
                for d in [egui::vec2(3., 3.), egui::vec2(3., -3.)] {
                    painter.line_segment([at - d, at + d], white);
                }
            }
        }
    }

    /// What has been collected, for a command's card: "2 points and a box".
    pub(in crate::app) fn summary(&self) -> egui::RichText {
        let points = self.clicks.len();
        egui::RichText::new(format!(
            "{points} point{}{}",
            if points == 1 { "" } else { "s" },
            if self.bounds.is_some() {
                " and a box"
            } else {
                ""
            }
        ))
        .size(text::SMALL)
        .color(egui::Color32::LIGHT_GRAY)
    }
}

fn inside(v: f32) -> bool {
    v.is_finite() && (0. ..=1.).contains(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(x: f32, y: f32, positive: bool) -> Click {
        Click { x, y, positive }
    }

    #[test]
    fn a_box_starts_over_and_clicks_join_it() {
        let mut c = Collector::default();
        assert!(c.click([0.5, 0.5], true, || None));
        assert!(c.drag([0.8, 0.9], [0.2, 0.1]));
        assert_eq!((c.clicks.len(), c.bounds), (0, Some([0.2, 0.1, 0.8, 0.9])));
        assert!(c.click([0.3, 0.4], false, || unreachable!("a box is there")));
        assert_eq!(
            c.input(),
            ViewerInput::Prompt {
                clicks: vec![at(0.3, 0.4, false)],
                bounds: Some(Bounds {
                    x0: 0.2,
                    y0: 0.1,
                    x1: 0.8,
                    y1: 0.9
                }),
            }
        );
        assert!(c.input().validate().is_ok());
    }

    #[test]
    fn the_drag_minimum_is_the_gestures_alone() {
        let mut c = Collector::default();
        assert!(!c.drag([0.5, 0.2], [0.501, 0.8]));
        assert!(!c.drag([0.2, 0.5], [0.8, 0.501]));
        assert_eq!(c.bounds, None);
        // A thin extent is a box all the same.
        assert!(c.click([0.0005, 0.5], false, || Some([0., 0., 0.001, 1.])));
        assert_eq!(c.bounds, Some([0., 0., 0.001, 1.]));
        assert!(c.input().validate().is_ok());
        // A small zoomed-in drag (e.g. a coat button) is accepted.
        assert!(c.drag([0.5, 0.5], [0.505, 0.505]));
        assert_eq!(c.bounds, Some([0.5, 0.5, 0.505, 0.505]));
    }

    #[test]
    fn a_negative_first_click_needs_something_to_leave_out_of() {
        let mut c = Collector::default();
        assert!(!c.click([0.5, 0.5], false, || None));
        assert!(c.clicks.is_empty());
        assert!(!c.click([1.5, 0.5], true, || None), "off the photo");
    }

    #[test]
    fn plain_clicks_stop_at_the_cap_and_need_no_box() {
        let mut c = Collector::default();
        assert!(c.add([0.5, 0.5], false), "a negative click needs no box");
        assert!(!c.add([0.5, 1.5], true), "off the photo");
        for _ in 1..MAX_CLICKS {
            assert!(c.add([0.25, 0.25], true));
        }
        assert!(!c.add([0.75, 0.75], true));
        assert_eq!(c.clicks.len(), MAX_CLICKS);
        assert_eq!(c.clicks[0], at(0.5, 0.5, false));
    }

    #[test]
    fn clicks_past_the_cap_are_sent_without_the_extra_point() {
        let mut c = Collector {
            clicks: vec![at(0.5, 0.5, true); MAX_CLICKS],
            ..Default::default()
        };
        assert!(c.click([0.1, 0.1], true, || None));
        assert_eq!(c.clicks.len(), MAX_CLICKS);
        assert!(!c.clicks.contains(&at(0.1, 0.1, true)));
    }

    #[test]
    fn drag_beyond_photo_clamps_to_image_boundary() {
        let mut c = Collector::default();
        assert!(c.drag([0.4, 0.3], [1.4, -0.5]));
        assert_eq!(c.bounds, Some([0.4, 0.0, 1.0, 0.3]));
        assert!(c.input().validate().is_ok());
    }

    #[test]
    fn pointer_gone_mid_drag_keeps_the_box_and_does_not_apply() {
        let ctx = egui::Context::default();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.));
        let photo = egui::Rect::from_min_max(egui::pos2(50., 50.), egui::pos2(150., 150.));
        let to_screen = |p: [f32; 2]| {
            egui::pos2(
                photo.left() + p[0] * photo.width(),
                photo.top() + p[1] * photo.height(),
            )
        };
        let to_image = |p: egui::Pos2| {
            [
                (p.x - photo.left()) / photo.width(),
                (p.y - photo.top()) / photo.height(),
            ]
        };
        let mut c = Collector::default();
        let frame = |c: &mut Collector, events: Vec<egui::Event>| -> Option<Gesture> {
            let mut out = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(area),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            let (_, response) =
                                ui.allocate_exact_size(area.size(), egui::Sense::click_and_drag());
                            out =
                                c.overlay(ui, &response, area, false, true, &to_screen, &to_image);
                        });
                },
            );
            output.textures_delta.clear();
            out
        };
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let start = egui::pos2(80., 80.);
        let mid = egui::pos2(120., 20.); // above the photo, on the backdrop
        let end = egui::pos2(140., 10.); // still on the backdrop

        assert_eq!(frame(&mut c, vec![egui::Event::PointerMoved(start)]), None);
        assert_eq!(frame(&mut c, vec![press(start, true)]), None);
        assert_eq!(frame(&mut c, vec![egui::Event::PointerMoved(mid)]), None);
        assert!(c.drag_from.is_some());
        assert!(c.drag_to.is_some());

        // Pointer leaves the window for two frames while the button stays held:
        // the drag is neither lost nor applied.
        assert_eq!(frame(&mut c, vec![egui::Event::PointerGone]), None);
        assert_eq!(frame(&mut c, vec![]), None);
        assert!(c.drag_from.is_some(), "drag_from preserved while outside");
        assert!(c.drag_to.is_some(), "drag_to preserved while outside");

        // Pointer returns and releases on the backdrop above the photo.
        assert_eq!(frame(&mut c, vec![egui::Event::PointerMoved(end)]), None);
        let gesture = frame(&mut c, vec![press(end, false)]);
        assert_eq!(
            gesture,
            Some(Gesture::Drag {
                from: to_image(start),
                to: to_image(end),
            })
        );
        // Clamped to [0, 1] when collected.
        if let Some(Gesture::Drag { from, to }) = gesture {
            assert!(c.drag(from, to));
            assert_eq!(c.bounds, Some([0.3, 0.0, 0.9, 0.3]));
        }
    }

    /// A drag that Escape stopped, or that ended with the pointer gone,
    /// asks for nothing, even when something drawn before the overlay (a
    /// dismissible message's Shift+Escape) took the key first.
    #[test]
    fn drag_stopped_while_pointer_gone_or_on_escape_does_not_apply() {
        // Escape alone or with the button let go in the same frame, and the
        // primary or another button let go.
        for (abort_by_escape, modifiers, release) in [
            (false, egui::Modifiers::NONE, None),
            (true, egui::Modifiers::NONE, None),
            (true, egui::Modifiers::SHIFT, None),
            (
                true,
                egui::Modifiers::SHIFT,
                Some(egui::PointerButton::Primary),
            ),
            (
                true,
                egui::Modifiers::SHIFT,
                Some(egui::PointerButton::Secondary),
            ),
        ] {
            let ctx = egui::Context::default();
            let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.));
            let to_screen = |p: [f32; 2]| egui::pos2(p[0] * 200., p[1] * 200.);
            let to_image = |p: egui::Pos2| [p.x / 200., p.y / 200.];
            let mut c = Collector::default();
            let frame = |c: &mut Collector, events: Vec<egui::Event>| -> Option<Gesture> {
                let mut out = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(area),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ui, |ui| {
                                ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::Escape)
                                });
                                let (_, response) = ui.allocate_exact_size(
                                    area.size(),
                                    egui::Sense::click_and_drag(),
                                );
                                out = c.overlay(
                                    ui, &response, area, false, true, &to_screen, &to_image,
                                );
                            });
                    },
                );
                output.textures_delta.clear();
                out
            };
            let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let a = egui::pos2(40., 40.);
            let b = egui::pos2(120., 120.);
            frame(&mut c, vec![egui::Event::PointerMoved(a)]);
            frame(&mut c, vec![press(a, true)]);
            frame(&mut c, vec![egui::Event::PointerMoved(b)]);
            assert!(c.drag_from.is_some());

            let out = if abort_by_escape {
                let escape = egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                };
                let released = release.map(|button| egui::Event::PointerButton {
                    pos: b,
                    button,
                    pressed: false,
                    modifiers,
                });
                frame(&mut c, std::iter::once(escape).chain(released).collect())
            } else {
                frame(&mut c, vec![press(b, false), egui::Event::PointerGone])
            };
            assert_eq!(
                out, None,
                "abort_by_escape={abort_by_escape} {modifiers:?} {release:?}"
            );
            assert!(c.drag_from.is_none());
            assert!(c.drag_to.is_none());
        }
    }
}
