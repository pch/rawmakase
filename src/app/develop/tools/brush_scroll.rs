//! The mouse wheel over the photo sizes the tool under it, as in Lightroom: the Remove
//! brush (and the selected spot), the mask brush shown and the Red Eye circle. With
//! Shift it changes the feather; with Option/Alt it sizes the mask's Erase brush.
//! Ctrl+wheel (Cmd+wheel on a Mac) is left to the viewport, which zooms with it.
use crate::app::Editor;
use crate::app::develop::state::Tool;
pub(in crate::app) use crate::edit_session::steps::Adjust;
use crate::edit_session::steps::Steps;
use eframe::egui;
use std::time::Duration;

/// Points of scrolling that count as one wheel notch, one `[` or `]` press.
const POINTS_PER_LINE: f32 = 40.;
/// Lines a page of scrolling counts as.
const LINES_PER_PAGE: f32 = 10.;
/// Scrolling with pauses shorter than this is one gesture, one History step.
const GESTURE_PAUSE: Duration = Duration::from_millis(400);

/// Which mask brush a scroll changes: the one in use, or Erase while Option/Alt is
/// held, as the cursor shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum MaskBrush {
    Current,
    Erase,
}

/// One wheel event over the photo: notches up (positive) or down, and what it changes,
/// from the modifiers held when it happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Scroll {
    pub(in crate::app) lines: f32,
    pub(in crate::app) adjust: Adjust,
    pub(in crate::app) brush: MaskBrush,
}
impl Scroll {
    /// This frame's wheel events. A sideways scroll counts only with Shift, which macOS
    /// turns a Shift+wheel into; a plain sideways trackpad swipe changes nothing. While
    /// a button is held (a stroke, a moved spot or correction) or in a frame that also
    /// has a click or a key, the wheel is left alone, so it never mixes into another
    /// gesture or History step. A key a shortcut already took counts too: the frame's
    /// raw input still has it.
    pub(in crate::app) fn read(i: &egui::InputState) -> Vec<Self> {
        let busy = i.pointer.any_down()
            || i.raw.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerButton { .. } | egui::Event::Key { pressed: true, .. }
                )
            });
        if busy {
            return Vec::new();
        }
        i.events
            .iter()
            .filter_map(|event| {
                let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                else {
                    return None;
                };
                // Ctrl+wheel (Cmd+wheel on a Mac) zooms the photo instead.
                if modifiers.command {
                    return None;
                }
                let amount = if modifiers.shift && delta.y == 0. {
                    delta.x
                } else {
                    delta.y
                };
                let lines = match unit {
                    egui::MouseWheelUnit::Point => amount / POINTS_PER_LINE,
                    egui::MouseWheelUnit::Line => amount,
                    egui::MouseWheelUnit::Page => amount * LINES_PER_PAGE,
                };
                (lines != 0.).then_some(Scroll {
                    lines,
                    adjust: Adjust::with_shift(modifiers.shift),
                    brush: if modifiers.alt {
                        MaskBrush::Erase
                    } else {
                        MaskBrush::Current
                    },
                })
            })
            .collect()
    }
    /// How far it steps a size or a feather: one notch as far as `[` or `]`.
    fn steps(self) -> Steps {
        Steps::Notches(self.lines)
    }
}

impl Editor {
    /// Records a scroll still being grouped as its own History step and hands it to
    /// Undo, before something that isn't an edit (a rating, a flag) is logged after it.
    pub(in crate::app) fn finish_wheel_gesture(&mut self) {
        self.release_gesture(crate::app::develop::gestures::id::WHEEL);
    }
    /// Whether the open tool has a size, which the wheel over the photo and `[` `]`
    /// change.
    pub(in crate::app) fn tool_has_size(&self) -> bool {
        self.view.retouching() || self.view.is(Tool::Mask) || self.view.is(Tool::RedEye)
    }
    /// Sizes the open tool's brush or circle (or its feather) by `scroll`, with the
    /// limits `[` and `]` keep. The selected spot follows, as it does for the keys; the
    /// mask brush changes only while one is shown.
    pub(in crate::app) fn scroll_tool_size(&mut self, scroll: Scroll) {
        if self.view.retouching() {
            // A spot being moved takes its size from where the drag began.
            if self.view.retouch.is_dragging() {
                return;
            }
            self.fit_retouch_selection();
            let selected = self
                .view
                .retouch
                .selected
                .filter(|&i| i < self.core.document.edit.recipe().retouch.len());
            if let Some(i) = selected {
                let mut brush = self.view.retouch.brush;
                let deadline = self.now() + GESTURE_PAUSE;
                self.edit_gesture(
                    crate::app::develop::gestures::id::WHEEL,
                    crate::app::develop::gestures::HoldKind::Timed { deadline },
                    None,
                    |r| {
                        let op = r.retouch.get_mut(i);
                        brush.step(scroll.adjust, scroll.steps(), op);
                    },
                );
                self.view.retouch.brush = brush;
            } else {
                // Only a selected spot's change is an edit; the brush for new
                // spots is a tool setting.
                self.view
                    .retouch
                    .brush
                    .step(scroll.adjust, scroll.steps(), None);
            }
        } else if self.view.is(Tool::Mask) && self.mask_brush_shown() {
            let t = &mut self.view.masking;
            let brush = match scroll.brush {
                MaskBrush::Erase => &mut t.brushes[2],
                MaskBrush::Current => &mut t.brushes[t.brush()],
            };
            match scroll.adjust {
                Adjust::Size => brush.size = scroll.steps().scale(brush.size).clamp(0.002, 0.5),
                Adjust::Feather => brush.feather = scroll.steps().feather(brush.feather),
            }
        } else if self.view.is(Tool::RedEye) && scroll.adjust == Adjust::Size {
            self.view.red_eye.step(scroll.steps());
        }
    }
}

#[cfg(test)]
#[path = "brush_scroll_editor_tests.rs"]
mod editor_tests;
