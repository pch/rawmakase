//! Slider Keys, a mode of Develop as LrSuperKeys is for Lightroom: hold a
//! slider's letter (E for Exposure) and press the arrows, turn the wheel, or
//! drag up and down on the photo to move it, Shift by more and Option by less.
//! Up and Right raise it. Like a slider's drag, the change is one History step
//! once the letter is let go. With a mask selected in Masking, the mask's
//! slider moves instead.
//!
//! Each slider's key is a command of the key map (`slider_keys:exposure` and
//! the rest, in the Slider Keys context), so Preferences > Shortcuts changes
//! or removes it. By default they are letters by their place on the keyboard,
//! as the Basic panel's keys are. While the mode is on, a press of one is its
//! own in Develop: it runs no command, and alone it changes nothing. A press
//! with other modifiers (Shift+W, Cmd+E) is the command's; so is a key of the
//! open tool (Crop's X and A). The on/off state is saved in the session.
//!
//! The keys and the wheel are read in `raw_input_hook`, before egui
//! ([`Editor::slider_key_input`]), and matched with the key map's chords
//! ([`FrameKeys::has_chord`]); what is taken never reaches egui. That relies on
//! two things of eframe and egui-winit, which a test reads in their source so an
//! upgrade that changes either fails it: the hook runs before egui reads the
//! frame's input, and the raw events come in order, each key's release among
//! them. Repeats are worked out here from the keys down by their place,
//! not from egui's own record, which goes by the key typed.
use crate::app::Editor;
use crate::app::develop::gestures::HoldKind;
use crate::app::develop::ops;
use crate::app::develop::panels::basic_keys;
use crate::app::develop::state::Tool;
use crate::app::shell::commands::Param;
use crate::app::shell::commands::registry::bindings;
use crate::app::shell::frame_keys::{FrameKeys, key_from_egui, mods_from_egui, press_from_egui};
use crate::app::shell::keymap::{Binding, Context, KeyCode, Mods, Press};
use crate::model::masks::MaskId;
use crate::model::params::{KeyStep, ParameterId};
use eframe::egui;
#[cfg(test)]
use eframe::egui::Key;

/// Each slider's key, in the key map. By default a letter of its name: Temp and
/// Tint by their color, Texture by its X, Clarity by its L and Saturation by its
/// A, since S is Shadows.
pub(in crate::app) static KEYS: [(&Binding, ParameterId); 13] = [
    (&bindings::SLIDER_EXPOSURE, ParameterId::Exposure),
    (&bindings::SLIDER_CONTRAST, ParameterId::Contrast),
    (&bindings::SLIDER_HIGHLIGHTS, ParameterId::Highlights),
    (&bindings::SLIDER_SHADOWS, ParameterId::Shadows),
    (&bindings::SLIDER_WHITES, ParameterId::Whites),
    (&bindings::SLIDER_BLACKS, ParameterId::Blacks),
    (&bindings::SLIDER_TEMP, ParameterId::Temperature),
    (&bindings::SLIDER_TINT, ParameterId::Tint),
    (&bindings::SLIDER_TEXTURE, ParameterId::Texture),
    (&bindings::SLIDER_CLARITY, ParameterId::Clarity),
    (&bindings::SLIDER_DEHAZE, ParameterId::Dehaze),
    (&bindings::SLIDER_VIBRANCE, ParameterId::Vibrance),
    (&bindings::SLIDER_SATURATION, ParameterId::Saturation),
];

/// A trackpad's scroll, in points, for one step; a mouse wheel's notch is one.
const WHEEL_POINTS: f32 = 12.;
/// Vertical pointer drag over the photo, in points, equal to one key step
/// (applied continuously per pixel rather than quantized to whole steps).
const DRAG_POINTS: f32 = 16.;
/// Synthetic pointer position emitted by Wayland stylus cancel
/// (`window_platform::tablet::PenEvent::Cancel`); never real drag travel.
#[cfg(target_os = "linux")]
const TABLET_CANCEL_POS: egui::Pos2 = crate::window_platform::tablet::CANCEL_POS;
#[cfg(not(target_os = "linux"))]
const TABLET_CANCEL_POS: egui::Pos2 = egui::pos2(-1.0e6, -1.0e6);

/// A primary-button drag over the photo while a slider key is held.
#[derive(Clone, Copy)]
struct Drag {
    /// The last pointer Y coordinate, in points.
    last_y: f32,
    /// False once the held key is released or interrupted, while still waiting
    /// to consume the matching pointer release so egui never sees an orphan one.
    active: bool,
}

#[derive(Default)]
pub(in crate::app) struct SliderKeys {
    pub(in crate::app) on: bool,
    /// The slider whose key is held, named as on a RAW file.
    held: Option<Held>,
    /// A primary-button drag over the photo started while a slider key was held.
    drag: Option<Drag>,
    /// Counts the letters taken up: each hold is a History step of its own.
    hold: u32,
    /// The places of the keys down, from their press to their release: a
    /// press of one of them is its repeat.
    down: Vec<KeyCode>,
    /// The places of the arrows pressed while a key was held: their repeats
    /// are the mode's until they are let go, though the key is let go first.
    arrows: Vec<KeyCode>,
    /// The steps the arrows, wheel and drag asked for, in order: what they
    /// move, the step's size, and signed step count (continuous for drag). A
    /// step waits for the next frame when another target's step is ahead of it.
    steps: Vec<(Target, KeyStep, f32)>,
    /// This frame's steps wait for the next: another key or the pointer was
    /// pressed with them, an edit of its own.
    wait: bool,
    /// Another key or the pointer was pressed this frame: the step under way ends.
    interrupted: bool,
    /// What the History step under way moves, once a step has moved it.
    moving: Option<Target>,
    /// A mask's slider a step moved, and the mask's identity, kept until the
    /// Masking drawer opens its folded subsection: a letter let go in the
    /// frame of its step ends [`Self::moving`] before the drawer draws again.
    /// Forgotten with the photo and when Masking is left
    /// ([`Self::forget_reveal`]), so that a step taken with the drawer hidden
    /// opens nothing later; kept by identity, so that a mask taking its place
    /// doesn't take it up either.
    reveal: Option<(ParameterId, MaskId)>,
    /// A trackpad's scroll short of a step, in steps.
    scrolled: f32,
    /// The slider's name and value, shown over the photo while it moves.
    shown: Option<(String, String)>,
}

/// A slider of a photo, or of one of its masks, while one letter is held:
/// what one History step moves.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    id: ParameterId,
    photo: Option<crate::catalog::PhotoId>,
    mask: Option<usize>,
    hold: u32,
}

impl SliderKeys {
    /// Creates Slider Keys state with `on` restored from the session.
    pub(in crate::app) fn new(on: bool) -> Self {
        Self {
            on,
            ..Default::default()
        }
    }
    /// Whether a slider-key drag over the photo is currently active.
    pub(in crate::app) fn dragging(&self) -> bool {
        self.drag.is_some_and(|d| d.active)
    }
    /// Keeps [`Self::down`] up to date with `event`; whether it is a repeat.
    fn track(&mut self, event: &egui::Event) -> bool {
        match event {
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                ..
            } => {
                let at = place(key_from_egui(*key), physical_key.map(key_from_egui));
                let repeat = self.down.contains(&at);
                if !pressed {
                    self.down.retain(|k| *k != at);
                    self.arrows.retain(|k| *k != at);
                } else if !repeat {
                    self.down.push(at);
                }
                repeat && *pressed
            }
            egui::Event::WindowFocused(false) => {
                self.down.clear();
                self.arrows.clear();
                false
            }
            _ => false,
        }
    }
    /// Whether a held letter has its History step under way.
    #[cfg(test)]
    pub(in crate::app) fn held(&self) -> bool {
        self.held.is_some() && self.moving.is_some()
    }
    /// The slider a held letter is moving, to light in its panel.
    pub(in crate::app) fn moved(&self) -> Option<ParameterId> {
        self.moving.map(|t| t.id)
    }
    /// Whether a held letter is currently moving a mask's slider.
    pub(in crate::app) fn moving_mask(&self) -> bool {
        self.held.is_some()
            && self
                .moving
                .is_some_and(|t| t.mask.is_some() && t.hold == self.hold)
    }
    /// The slider a step last moved on the mask `mask`, for its folded
    /// subsection to open; taken once. One left for another mask is dropped.
    pub(in crate::app) fn take_reveal(&mut self, mask: Option<MaskId>) -> Option<ParameterId> {
        self.reveal
            .take()
            .filter(|&(_, of)| Some(of) == mask)
            .map(|(id, _)| id)
    }
    /// Forgets the slider a step left to reveal.
    pub(in crate::app) fn forget_reveal(&mut self) {
        self.reveal = None;
    }
    #[cfg(test)]
    pub(in crate::app) fn set_moving_for_test(&mut self, id: ParameterId) {
        self.moving = Some(Target {
            id,
            photo: None,
            mask: Some(0),
            hold: 0,
        });
    }
}

/// A slider's key held down.
#[derive(Clone, Copy)]
struct Held {
    id: ParameterId,
    /// Where it is on the keyboard, or the key when that is unknown.
    place: KeyCode,
    /// Taken up with Cmd or Ctrl: its arrows and wheel come with them too.
    chord: bool,
}

/// Where a key is on the keyboard, or the key typed when that is unknown.
fn place(key: KeyCode, physical: Option<KeyCode>) -> KeyCode {
    physical.unwrap_or(key)
}

/// The mask slider of a Basic slider: a mask has no Vibrance.
pub(in crate::app) use crate::app::develop::ops::local_parameter_id as local;

fn size(modifiers: Mods) -> KeyStep {
    if modifiers.contains(Mods::ALT) {
        KeyStep::Fine
    } else if modifiers.contains(Mods::SHIFT) {
        KeyStep::Large
    } else {
        KeyStep::Normal
    }
}

impl Editor {
    /// Toggles Slider Keys mode and saves the choice to the session.
    pub(in crate::app) fn toggle_slider_keys(&mut self) {
        self.view.slider_keys.on ^= true;
        let _ = self.save_session();
    }

    /// What a step of `id` in the hold `hold` moves now: the selected mask's
    /// slider in Masking.
    fn slider_target(&self, id: ParameterId, hold: u32) -> Target {
        Target {
            id,
            hold,
            photo: self.core.document.catalog_photo,
            mask: self.selected_mask().filter(|_| self.view.is(Tool::Mask)),
        }
    }

    /// Takes the slider keys, and the arrows and wheel while one is held, from
    /// the raw input in the order they came, before egui reads it: no command,
    /// view or slider sees what is taken, and the wheel is taken before egui
    /// smooths it. A key is held by its place on the keyboard, from its press
    /// to its release; another press of that place is its repeat. The steps
    /// wait for the end of the frame: [`Self::slider_key_steps`].
    pub(in crate::app) fn slider_key_input(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
    ) {
        let ready = self.view.slider_keys.on
            && self.core.module == crate::app::Module::Develop
            && self.basic_keys_ready(ctx);
        let tool = self.key_tool();
        let photo = self.core.document.catalog_photo;
        let mask = self.slider_target(ParameterId::Exposure, 0).mask;
        let viewport = self.view.viewport_rect;
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        let mut drag_mods = mods_from_egui(ctx.input(|i| i.modifiers));
        let keys = &mut self.view.slider_keys;
        if !ready {
            for event in &raw.events {
                keys.track(event);
            }
            keys.held = None;
            keys.drag = None;
            keys.scrolled = 0.;
            keys.steps.clear();
            keys.wait = false;
            // The arrows' repeats are their commands' again.
            keys.arrows.clear();
            return;
        }
        let frame = FrameKeys::before_frame(ctx, self.core.keymap.effective());
        // A key of the open tool is the tool's.
        let tools_key = |press: &Press| {
            tool.is_some_and(|tool| {
                bindings::ALL
                    .iter()
                    .filter(|b| b.context == Context::Tool(tool))
                    .any(|b| frame.has_chord(press, b, Mods::NONE))
            })
        };
        // Another key or a pointer press with the frame's steps: an edit of its own.
        let mut others = false;
        raw.events.retain(|event| {
            let repeat = keys.track(event);
            let target = |id| Target {
                id,
                photo,
                mask,
                hold: keys.hold,
            };
            match event {
                // The window lost the keys: none is held any more.
                egui::Event::WindowFocused(false) => {
                    keys.held = None;
                    keys.drag = None;
                    keys.scrolled = 0.;
                    return true;
                }
                egui::Event::PointerGone => {
                    keys.drag = None;
                    return true;
                }
                egui::Event::ModifiersChanged(modifiers) => {
                    drag_mods = mods_from_egui(*modifiers);
                    return true;
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    drag_mods = mods_from_egui(*modifiers);
                    if *pressed {
                        let cmd = modifiers.command || modifiers.ctrl;
                        let over_viewport = viewport.is_some_and(|r| r.contains(*pos))
                            && ctx
                                .layer_id_at(*pos)
                                .is_none_or(|layer| layer.order == egui::Order::Background);
                        if *button == egui::PointerButton::Primary
                            && keys.drag.is_none()
                            && !pointer_down
                            && over_viewport
                            && keys.held.is_some_and(|h| !cmd || h.chord)
                        {
                            keys.drag = Some(Drag {
                                last_y: pos.y,
                                active: true,
                            });
                            return false;
                        }
                        if let Some(d) = &mut keys.drag {
                            d.active = false;
                        }
                        others = true;
                        return true;
                    }
                    if *button == egui::PointerButton::Primary && keys.drag.is_some() {
                        keys.drag = None;
                        return false;
                    }
                    return true;
                }
                egui::Event::PointerMoved(pos) => {
                    let Some(drag) = &mut keys.drag else {
                        return true;
                    };
                    if *pos == TABLET_CANCEL_POS {
                        drag.active = false;
                        return false;
                    }
                    if !drag.active {
                        return true;
                    }
                    let cmd = drag_mods.contains(Mods::CMD) || drag_mods.contains(Mods::CTRL);
                    if let Some(id) = keys.held.filter(|h| !cmd || h.chord).map(|h| h.id) {
                        let dy = drag.last_y - pos.y;
                        drag.last_y = pos.y;
                        if dy.is_finite() && dy != 0. {
                            keys.steps
                                .push((target(id), size(drag_mods), dy / DRAG_POINTS));
                        }
                    } else {
                        drag.last_y = pos.y;
                    }
                    return false;
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: false,
                    modifiers,
                    ..
                } => {
                    drag_mods = mods_from_egui(*modifiers);
                    if keys.held.is_none_or(|h| {
                        h.place != place(key_from_egui(*key), physical_key.map(key_from_egui))
                    }) {
                        return true;
                    }
                    keys.held = None;
                    keys.scrolled = 0.;
                    if let Some(d) = &mut keys.drag {
                        d.active = false;
                    }
                    return false;
                }
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } => {
                    // With Cmd or Ctrl the wheel keeps its own use, unless the key
                    // was taken up with them.
                    let cmd = modifiers.command || modifiers.ctrl;
                    let Some(id) = keys.held.filter(|h| !cmd || h.chord).map(|h| h.id) else {
                        return true;
                    };
                    // Shift turns a mouse wheel sideways on macOS.
                    let d = if delta.y == 0. { delta.x } else { delta.y };
                    keys.scrolled += match unit {
                        egui::MouseWheelUnit::Point => d / WHEEL_POINTS,
                        _ => d,
                    };
                    let whole = keys.scrolled.trunc();
                    keys.scrolled -= whole;
                    for _ in 0..whole.abs() as usize {
                        keys.steps.push((
                            target(id),
                            size(mods_from_egui(*modifiers)),
                            if whole > 0. { 1. } else { -1. },
                        ));
                    }
                    return false;
                }
                _ => {}
            }
            let Some(press) = press_from_egui(event) else {
                return true;
            };
            drag_mods = press.mods;
            let chord = press.mods.contains(Mods::CMD) || press.mods.contains(Mods::CTRL);
            let at = place(press.key, press.physical);
            let holding = keys.held.is_some_and(|h| h.place == at);
            let up = match press.key {
                KeyCode::ArrowUp | KeyCode::ArrowRight => Some(true),
                KeyCode::ArrowDown | KeyCode::ArrowLeft => Some(false),
                _ => None,
            };
            let tools = tools_key(&press);
            // While a key is held the arrows step its slider, though one is
            // another slider's key, unless it is the open tool's or the held key
            // itself; with Cmd or Ctrl only when it was taken up so.
            if let Some(h) = keys.held
                && let Some(up) = up
                && !holding
                && !tools
                && (!chord || h.chord)
            {
                if !keys.arrows.contains(&at) {
                    keys.arrows.push(at);
                }
                keys.steps
                    .push((target(h.id), size(press.mods), if up { 1. } else { -1. }));
                return false;
            }
            // An arrow pressed for a step, the key let go first: its repeats
            // move nothing, rather than reach the arrow's command (Next photo).
            if up.is_some() && repeat && keys.arrows.contains(&at) {
                return false;
            }
            // The held key's repeats are the mode's, but for the open tool's key
            // (Crop's Shift+X), which is the tool's: egui never saw the press, so
            // it would take a repeat with Cmd or Ctrl as a command's first press.
            // With Cmd or Ctrl pressed since, one ends the step under way and
            // moves nothing.
            if holding {
                if tools {
                    others = true;
                    return true;
                }
                if chord && !keys.held.is_some_and(|h| h.chord) {
                    others = true;
                }
                return false;
            }
            // Two sliders on one key are a conflict the key map reports: neither.
            let mut sliders = KEYS
                .iter()
                .filter(|(b, _)| !tools && frame.has_chord(&press, b, Mods::NONE))
                .map(|(_, id)| *id);
            let slider = sliders.next().filter(|_| sliders.next().is_none());
            // A repeat of a key pressed for something else (Cmd+E, Cmd let go)
            // takes up no slider.
            if let Some(id) = slider.filter(|_| !repeat) {
                // A press of a slider's key takes it up: each hold its own step.
                keys.scrolled = 0.;
                if let Some(d) = &mut keys.drag {
                    d.active = false;
                }
                keys.hold = keys.hold.wrapping_add(1);
                keys.held = Some(Held {
                    id,
                    place: at,
                    chord,
                });
                return false;
            }
            if !crate::app::shell::keymap::is_modifier(press.key) {
                if let Some(d) = &mut keys.drag {
                    d.active = false;
                }
                others = true;
            }
            true
        });
        keys.wait = others && !keys.steps.is_empty();
        keys.interrupted = others;
    }

    /// Ends the step under way once its key is let go, what it moves is no
    /// longer what a step would move (another mask, Masking closed, another
    /// photo), or another key or a pointer press came with it.
    pub(in crate::app) fn slider_keys(&mut self) {
        let keys = &mut self.view.slider_keys;
        let interrupted = std::mem::take(&mut keys.interrupted);
        let Some(moving) = keys.moving else {
            self.show_held_slider();
            return;
        };
        let ended = interrupted
            || match keys.steps.first() {
                Some(next) => next.0 != moving,
                None => {
                    keys.held.is_none_or(|h| h.id != moving.id)
                        || keys.hold != moving.hold
                        || self.slider_target(moving.id, moving.hold) != moving
                }
            };
        if ended {
            self.end_slider_step();
            self.show_held_slider();
        }
    }

    /// The held slider's name and value over the photo from its key's press,
    /// before it moves; gone once the key is let go.
    fn show_held_slider(&mut self) {
        let keys = &self.view.slider_keys;
        if keys.moving.is_some() {
            return;
        }
        let shown = keys
            .held
            .and_then(|h| self.slider_shown(self.slider_target(h.id, keys.hold)));
        self.view.slider_keys.shown = shown;
    }

    /// `target`'s name and value as the label shows them.
    fn slider_shown(&self, target: Target) -> Option<(String, String)> {
        let id = target.id;
        let photo = self.core.document.metadata.as_ref();
        // A mask's Temp and Tint stay on for a monochrome photo, as in its panel.
        if target.mask.is_none() && !basic_keys::enabled(id, photo) {
            return None;
        }
        let recipe = self.core.document.edit.recipe();
        if let Some(index) = target.mask {
            let mask = recipe.masks.get(index)?;
            let mut adjust = mask.adjust;
            // A mask has no Vibrance.
            let text = Param::Setting(id).local_set(&mut adjust, None, 0).ok()?;
            let name = crate::model::masks::display_name(&recipe.masks, index);
            return Some((format!("{name} {}", id.descriptor().label), text));
        }
        let id = id.for_photo(photo);
        let value = *id.value_mut(&mut recipe.clone());
        Some((id.descriptor().label.to_owned(), id.text(value)))
    }

    /// Ends the History step Slider Keys has under way.
    fn end_slider_step(&mut self) {
        self.release_gesture(crate::app::develop::gestures::id::SLIDER_KEYS);
        let keys = &mut self.view.slider_keys;
        keys.moving = None;
        keys.shown = None;
    }

    /// Moves the sliders the steps [`Self::slider_keys`] took, last in the frame's
    /// edit, on the photo the frame ends on: one History step while the letter
    /// is held. Only the first slider's steps: another's wait for the next frame,
    /// which ends this step first.
    pub(in crate::app) fn slider_key_steps(&mut self, ctx: &egui::Context) {
        let keys = &mut self.view.slider_keys;
        let Some(&(target, ..)) = keys.steps.first() else {
            return;
        };
        // Read before the frame: a window opened or a close asked for in it
        // since leaves the photo alone.
        if !self.basic_keys_ready(ctx) {
            self.view.slider_keys.steps.clear();
            return;
        }
        let keys = &mut self.view.slider_keys;
        // While a pointer button is down, a drag may be under way: its own step.
        if std::mem::take(&mut keys.wait) || ctx.input(|i| i.pointer.any_down()) {
            self.core.wake_now();
            return;
        }
        let ahead = keys.steps.iter().take_while(|s| s.0 == target).count();
        // The photo, the mask or History moved on in this frame: the steps were
        // for what was there.
        if self.slider_target(target.id, target.hold) != target {
            self.view.slider_keys.steps.drain(..ahead);
            self.core.wake_now();
            return;
        }
        if self.view.slider_keys.moving.is_some_and(|m| m != target) {
            // Another slider, mask or hold: its own step, from the next frame.
            self.core.wake_now();
            return;
        }
        if self.view.slider_keys.moving.is_none() {
            // A drag or earlier hold that ended while the steps waited is a step of its own.
            self.release_gesture(crate::app::develop::gestures::id::SLIDER_KEYS);
            self.finish_gesture();
        }
        let keys = &mut self.view.slider_keys;
        let steps: Vec<(KeyStep, f32)> = keys
            .steps
            .drain(..ahead)
            .map(|(_, size, amount)| (size, amount))
            .collect();
        if !keys.steps.is_empty() {
            self.core.wake_now();
        }
        let id = target.id;
        let photo = self.core.document.metadata.clone();
        if target.mask.is_none() && !basic_keys::enabled(id, photo.as_ref()) {
            return;
        }
        let mut draft = self.core.document.edit.recipe().clone();
        let Some(outcome) =
            ops::apply_key_steps(&mut draft, id, target.mask, &steps, photo.as_ref())
        else {
            return;
        };
        self.view.slider_keys.moving = Some(target);
        if outcome.changed {
            let step = outcome.step();
            self.edit_gesture(
                crate::app::develop::gestures::id::SLIDER_KEYS,
                HoldKind::Key,
                step,
                |r| *r = draft,
            );
        }
        let mask = target.mask.and_then(|m| self.core.document.edit.mask_id(m));
        let keys = &mut self.view.slider_keys;
        if let Some(mask) = mask {
            keys.reveal = Some((target.id, mask));
        }
        keys.shown = Some((outcome.label, outcome.text));
        self.core.wake_now();
    }

    /// The held slider's name and value, over the top of the photo.
    pub(in crate::app) fn slider_keys_label(&self, ctx: &egui::Context) {
        if self.view.slider_keys.dragging() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let Some((label, value)) = &self.view.slider_keys.shown else {
            return;
        };
        let top = self
            .view
            .shown_rect
            .map_or(ctx.content_rect().center_top(), |r| r.center_top());
        egui::Area::new(egui::Id::new("slider_keys"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(top + egui::vec2(0., crate::app::ui::design::space::XL))
            .show(ctx, |ui| {
                // Flat, as the rest of the photo's overlays.
                egui::Frame::popup(ui.style())
                    .shadow(egui::Shadow::NONE)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("{label}  {value}")).strong(),
                            )
                            .extend(),
                        );
                    });
            });
    }
}

#[cfg(test)]
#[path = "slider_keys_tests.rs"]
mod tests;
