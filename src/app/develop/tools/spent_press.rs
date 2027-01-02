//! A press on the photo made to draw a mask shape that was then dropped, and
//! the viewport's frame-by-frame account of it.
use eframe::egui::{self, NUM_POINTER_BUTTONS, PointerButton, Pos2};

/// A press made to draw a waiting shape, or to pick a mask's light, whose
/// shape or selector was then dropped (an Undo or another History move,
/// Delete, Escape, another mask chosen, Masking closed). It starts no drag on the photo in Masking, and its release is
/// neither a click on the photo nor the photo's zoom, whichever tool is
/// open by then. It lasts from the drop until every button is up, so a
/// second button pressed meanwhile is part of it; a press after that is
/// the user's own. Its release is no click either: egui counts it as one,
/// but a click right after it, on the same spot or not, is counted as if
/// it never was ([`SpentPress::repeated_click`]).
///
/// It is followed a frame at a time, and egui reports a click for a frame,
/// so a frame that holds more than the spent press is spent as a whole:
/// - a frame holding both the spent release and a whole new click (press
///   and release) spends that click too, which then does nothing;
/// - a frame holding the key or Undo that drops the shape, the release of
///   the press made for it and a new press spends the new press as well.
///
/// A new press in a later frame than the drop's, even in the frame of the
/// spent release, is the user's own from its first frame on; only that
/// frame's click is kept from the photo.
///
/// Another tool opened while it is still held (its key pressed with the
/// button down) is not kept from it: that tool's own drag still starts.
/// The viewport's pan and zoom are, and an eyedropper's pick.
///
/// A drop outside a UI pass (a selection finishing, or a command, while
/// the window is hidden) reads the buttons of the pass before as if they
/// were the next one's: egui offers no way to tell. The next pass's click,
/// or its press while held, is then spent with it.
#[derive(Debug, Default)]
pub(in crate::app) struct SpentPress {
    /// The egui pass of the drop that spent the buttons, while any is held.
    since: Option<u64>,
    clicks: Clicks,
}
/// The clicks the viewport saw, kept to count a double or triple click
/// without a spent release among them, as egui counts them otherwise.
#[derive(Debug, Default)]
struct Clicks {
    /// When the last spent release that egui counted as a click was, in
    /// egui's seconds.
    spent: Option<f64>,
    /// The last click that was no spent release: when and where.
    last: Option<(f64, Pos2)>,
    /// When the click before that one was.
    before: Option<f64>,
    /// Whether the click of the egui pass given is a second or third in a
    /// row, counted here while a spent release is recent enough for egui to
    /// count it. Any other pass's click, or one in a pass the photo didn't
    /// follow (none drawn yet), is egui's to count.
    repeated: Option<(u64, bool)>,
}

/// [`SpentPress::since`] for buttons spent as the next frame the photo
/// runs began.
const HELD: u64 = u64::MAX;

impl SpentPress {
    /// The shape waiting to be drawn was dropped where the photo's buttons
    /// can't be read (the tool changed): the buttons held as the photo's
    /// next frame begins are spent until all are up. With none held, the
    /// photo's next frame is no one's.
    pub(in crate::app) fn spend_held(&mut self) {
        self.since.get_or_insert(HELD);
    }
    /// A waiting shape was dropped now: whatever button is held, or was
    /// pressed or let go in this pass, was pressed to draw it. In a pass
    /// whose photo has not run yet, that includes a press that began in it.
    pub(in crate::app) fn spend(&mut self, ctx: &egui::Context) {
        let touched = ctx.input(|i| i.pointer.any_down() || buttons(i).next().is_some());
        if touched {
            self.since = Some(ctx.cumulative_pass_nr());
        }
    }

    /// The viewport's account of the pointer, once a frame before any tool
    /// sees it: whether a spent press is held or let go in this frame.
    pub(in crate::app) fn frame(&mut self, ctx: &egui::Context) -> bool {
        let pass = ctx.cumulative_pass_nr();
        let spent = ctx.input(|i| match self.since {
            None => false,
            // Spent in this very pass, before the photo ran: every press of
            // it was under way then.
            Some(since) if since == pass => {
                if !i.pointer.any_down() {
                    self.since = None;
                }
                true
            }
            Some(_) => {
                // The buttons as this pass began, then each press and release
                // in order: the spent press is over once none is held.
                let mut held = [false; NUM_POINTER_BUTTONS];
                for (b, down) in held.iter_mut().enumerate() {
                    *down = buttons(i)
                        .find(|(button, _)| *button as usize == b)
                        .map_or(i.pointer.button_down(BUTTONS[b]), |(_, pressed)| !pressed);
                }
                let spent = held.contains(&true);
                if spent {
                    for (button, pressed) in buttons(i) {
                        held[button as usize] = pressed;
                        if !held.contains(&true) {
                            break;
                        }
                    }
                }
                if !held.contains(&true) {
                    self.since = None;
                }
                spent
            }
        });
        // Where it was let go, as egui counts it.
        let click = ctx.input(|i| {
            let released = i.events.iter().rev().find_map(|e| match e {
                egui::Event::PointerButton {
                    pos,
                    pressed: false,
                    ..
                } => Some(*pos),
                _ => None,
            });
            let at = released.or(i.pointer.interact_pos());
            i.pointer
                .any_click()
                .then_some(at)
                .flatten()
                .map(|at| (i.time, at))
        });
        let (delay, distance) = ctx.options(|o| {
            let i = &o.input_options;
            (i.max_double_click_delay, i.max_click_dist)
        });
        self.clicks.click(pass, click, spent, delay, distance);
        spent
    }

    /// Whether `response` was clicked with the primary button in this frame,
    /// a second or third time in a row. egui counts a spent release as a
    /// click; this does not.
    pub(in crate::app) fn repeated_click(&self, response: &egui::Response) -> bool {
        let pass = response.ctx.cumulative_pass_nr();
        response.clicked_by(PointerButton::Primary)
            && match self.clicks.repeated {
                Some((counted, repeated)) if counted == pass => repeated,
                _ => response.double_clicked() || response.triple_clicked(),
            }
    }
}

impl Clicks {
    /// The click of egui pass `pass`, if any, at `(time, where)`; `spent`
    /// when it is a spent release. egui makes a click the second of a
    /// double when it comes within `delay` seconds and `distance` points of
    /// the click before, and the third of a triple within twice `delay` of
    /// the click before that; so does this, leaving out spent releases.
    fn click(
        &mut self,
        pass: u64,
        click: Option<(f64, Pos2)>,
        spent: bool,
        delay: f64,
        distance: f32,
    ) {
        self.repeated = None;
        let Some((now, at)) = click else {
            return;
        };
        if spent {
            self.spent = Some(now);
            self.repeated = Some((pass, false));
            return;
        }
        if self.spent.is_some_and(|t| now - t < 2. * delay) {
            let near = self.last.is_some_and(|(_, p)| p.distance(at) < distance);
            let double = self.last.is_some_and(|(t, _)| now - t < delay);
            let triple = self.before.is_some_and(|t| now - t < 2. * delay);
            self.repeated = Some((pass, near && (double || triple)));
        }
        self.before = self.last.map(|(t, _)| t);
        self.last = Some((now, at));
    }
}

const BUTTONS: [PointerButton; NUM_POINTER_BUTTONS] = [
    PointerButton::Primary,
    PointerButton::Secondary,
    PointerButton::Middle,
    PointerButton::Extra1,
    PointerButton::Extra2,
];

/// This pass's presses and releases, in order.
fn buttons(i: &egui::InputState) -> impl Iterator<Item = (PointerButton, bool)> + '_ {
    i.events.iter().filter_map(|e| match e {
        egui::Event::PointerButton {
            button, pressed, ..
        } => Some((*button, *pressed)),
        _ => None,
    })
}
