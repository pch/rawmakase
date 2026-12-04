//! `egui` input adapter for [`crate::app::shell::keymap`]: translates
//! `egui::Key`, `egui::Modifiers` and `egui::Event` into plain keymap types
//! and arbitrates the frame's key presses through [`FrameKeys`].
//!
//! What stays outside, read in place: held modifiers and gestures, the "any key"
//! checks that stop a glide or cancel a pending click, dialogs' Enter and Escape,
//! text fields, popup-local keys, the hovered slider's Up and Down, the curve's
//! Delete, and the keys the macOS menu injects for a text field.
use crate::app::shell::keymap::{
    Binding, Chord, Default, Effective, KeyCode, Live, Mods, PerFrame, Press, Reading, is_modifier,
    matches_any, reading, rules,
};
use eframe::egui::{self, Key, Modifiers};
use std::{borrow::Cow, sync::Arc};

/// Translates an `egui::Key` into a UI-free [`KeyCode`].
pub(in crate::app) const fn key_from_egui(key: Key) -> KeyCode {
    match key {
        Key::ArrowDown => KeyCode::ArrowDown,
        Key::ArrowLeft => KeyCode::ArrowLeft,
        Key::ArrowRight => KeyCode::ArrowRight,
        Key::ArrowUp => KeyCode::ArrowUp,
        Key::Escape => KeyCode::Escape,
        Key::Tab => KeyCode::Tab,
        Key::Backspace => KeyCode::Backspace,
        Key::Enter => KeyCode::Enter,
        Key::Space => KeyCode::Space,
        Key::Insert => KeyCode::Insert,
        Key::Delete => KeyCode::Delete,
        Key::Home => KeyCode::Home,
        Key::End => KeyCode::End,
        Key::PageUp => KeyCode::PageUp,
        Key::PageDown => KeyCode::PageDown,
        Key::Copy => KeyCode::Copy,
        Key::Cut => KeyCode::Cut,
        Key::Paste => KeyCode::Paste,
        Key::Colon => KeyCode::Colon,
        Key::Comma => KeyCode::Comma,
        Key::Backslash => KeyCode::Backslash,
        Key::Slash => KeyCode::Slash,
        Key::Pipe => KeyCode::Pipe,
        Key::Questionmark => KeyCode::Questionmark,
        Key::Exclamationmark => KeyCode::Exclamationmark,
        Key::OpenBracket => KeyCode::OpenBracket,
        Key::CloseBracket => KeyCode::CloseBracket,
        Key::OpenCurlyBracket => KeyCode::OpenCurlyBracket,
        Key::CloseCurlyBracket => KeyCode::CloseCurlyBracket,
        Key::Backtick => KeyCode::Backtick,
        Key::Minus => KeyCode::Minus,
        Key::Period => KeyCode::Period,
        Key::Plus => KeyCode::Plus,
        Key::Equals => KeyCode::Equals,
        Key::Semicolon => KeyCode::Semicolon,
        Key::Quote => KeyCode::Quote,
        Key::Num0 => KeyCode::Num0,
        Key::Num1 => KeyCode::Num1,
        Key::Num2 => KeyCode::Num2,
        Key::Num3 => KeyCode::Num3,
        Key::Num4 => KeyCode::Num4,
        Key::Num5 => KeyCode::Num5,
        Key::Num6 => KeyCode::Num6,
        Key::Num7 => KeyCode::Num7,
        Key::Num8 => KeyCode::Num8,
        Key::Num9 => KeyCode::Num9,
        Key::A => KeyCode::A,
        Key::B => KeyCode::B,
        Key::C => KeyCode::C,
        Key::D => KeyCode::D,
        Key::E => KeyCode::E,
        Key::F => KeyCode::F,
        Key::G => KeyCode::G,
        Key::H => KeyCode::H,
        Key::I => KeyCode::I,
        Key::J => KeyCode::J,
        Key::K => KeyCode::K,
        Key::L => KeyCode::L,
        Key::M => KeyCode::M,
        Key::N => KeyCode::N,
        Key::O => KeyCode::O,
        Key::P => KeyCode::P,
        Key::Q => KeyCode::Q,
        Key::R => KeyCode::R,
        Key::S => KeyCode::S,
        Key::T => KeyCode::T,
        Key::U => KeyCode::U,
        Key::V => KeyCode::V,
        Key::W => KeyCode::W,
        Key::X => KeyCode::X,
        Key::Y => KeyCode::Y,
        Key::Z => KeyCode::Z,
        Key::F1 => KeyCode::F1,
        Key::F2 => KeyCode::F2,
        Key::F3 => KeyCode::F3,
        Key::F4 => KeyCode::F4,
        Key::F5 => KeyCode::F5,
        Key::F6 => KeyCode::F6,
        Key::F7 => KeyCode::F7,
        Key::F8 => KeyCode::F8,
        Key::F9 => KeyCode::F9,
        Key::F10 => KeyCode::F10,
        Key::F11 => KeyCode::F11,
        Key::F12 => KeyCode::F12,
        Key::F13 => KeyCode::F13,
        Key::F14 => KeyCode::F14,
        Key::F15 => KeyCode::F15,
        Key::F16 => KeyCode::F16,
        Key::F17 => KeyCode::F17,
        Key::F18 => KeyCode::F18,
        Key::F19 => KeyCode::F19,
        Key::F20 => KeyCode::F20,
        Key::F21 => KeyCode::F21,
        Key::F22 => KeyCode::F22,
        Key::F23 => KeyCode::F23,
        Key::F24 => KeyCode::F24,
        Key::F25 => KeyCode::F25,
        Key::F26 => KeyCode::F26,
        Key::F27 => KeyCode::F27,
        Key::F28 => KeyCode::F28,
        Key::F29 => KeyCode::F29,
        Key::F30 => KeyCode::F30,
        Key::F31 => KeyCode::F31,
        Key::F32 => KeyCode::F32,
        Key::F33 => KeyCode::F33,
        Key::F34 => KeyCode::F34,
        Key::F35 => KeyCode::F35,
        Key::BrowserBack => KeyCode::BrowserBack,
        Key::ShiftLeft => KeyCode::ShiftLeft,
        Key::ShiftRight => KeyCode::ShiftRight,
        Key::ControlLeft => KeyCode::ControlLeft,
        Key::ControlRight => KeyCode::ControlRight,
        Key::AltLeft => KeyCode::AltLeft,
        Key::AltRight => KeyCode::AltRight,
        Key::SuperLeft => KeyCode::SuperLeft,
        Key::SuperRight => KeyCode::SuperRight,
        Key::IntlBackslash => KeyCode::IntlBackslash,
    }
}

/// Translates a [`KeyCode`] back into an `egui::Key`.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::app) const fn key_to_egui(key: KeyCode) -> Key {
    match key {
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::Escape => Key::Escape,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Enter => Key::Enter,
        KeyCode::Space => Key::Space,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Copy => Key::Copy,
        KeyCode::Cut => Key::Cut,
        KeyCode::Paste => Key::Paste,
        KeyCode::Colon => Key::Colon,
        KeyCode::Comma => Key::Comma,
        KeyCode::Backslash => Key::Backslash,
        KeyCode::Slash => Key::Slash,
        KeyCode::Pipe => Key::Pipe,
        KeyCode::Questionmark => Key::Questionmark,
        KeyCode::Exclamationmark => Key::Exclamationmark,
        KeyCode::OpenBracket => Key::OpenBracket,
        KeyCode::CloseBracket => Key::CloseBracket,
        KeyCode::OpenCurlyBracket => Key::OpenCurlyBracket,
        KeyCode::CloseCurlyBracket => Key::CloseCurlyBracket,
        KeyCode::Backtick => Key::Backtick,
        KeyCode::Minus => Key::Minus,
        KeyCode::Period => Key::Period,
        KeyCode::Plus => Key::Plus,
        KeyCode::Equals => Key::Equals,
        KeyCode::Semicolon => Key::Semicolon,
        KeyCode::Quote => Key::Quote,
        KeyCode::Num0 => Key::Num0,
        KeyCode::Num1 => Key::Num1,
        KeyCode::Num2 => Key::Num2,
        KeyCode::Num3 => Key::Num3,
        KeyCode::Num4 => Key::Num4,
        KeyCode::Num5 => Key::Num5,
        KeyCode::Num6 => Key::Num6,
        KeyCode::Num7 => Key::Num7,
        KeyCode::Num8 => Key::Num8,
        KeyCode::Num9 => Key::Num9,
        KeyCode::A => Key::A,
        KeyCode::B => Key::B,
        KeyCode::C => Key::C,
        KeyCode::D => Key::D,
        KeyCode::E => Key::E,
        KeyCode::F => Key::F,
        KeyCode::G => Key::G,
        KeyCode::H => Key::H,
        KeyCode::I => Key::I,
        KeyCode::J => Key::J,
        KeyCode::K => Key::K,
        KeyCode::L => Key::L,
        KeyCode::M => Key::M,
        KeyCode::N => Key::N,
        KeyCode::O => Key::O,
        KeyCode::P => Key::P,
        KeyCode::Q => Key::Q,
        KeyCode::R => Key::R,
        KeyCode::S => Key::S,
        KeyCode::T => Key::T,
        KeyCode::U => Key::U,
        KeyCode::V => Key::V,
        KeyCode::W => Key::W,
        KeyCode::X => Key::X,
        KeyCode::Y => Key::Y,
        KeyCode::Z => Key::Z,
        KeyCode::F1 => Key::F1,
        KeyCode::F2 => Key::F2,
        KeyCode::F3 => Key::F3,
        KeyCode::F4 => Key::F4,
        KeyCode::F5 => Key::F5,
        KeyCode::F6 => Key::F6,
        KeyCode::F7 => Key::F7,
        KeyCode::F8 => Key::F8,
        KeyCode::F9 => Key::F9,
        KeyCode::F10 => Key::F10,
        KeyCode::F11 => Key::F11,
        KeyCode::F12 => Key::F12,
        KeyCode::F13 => Key::F13,
        KeyCode::F14 => Key::F14,
        KeyCode::F15 => Key::F15,
        KeyCode::F16 => Key::F16,
        KeyCode::F17 => Key::F17,
        KeyCode::F18 => Key::F18,
        KeyCode::F19 => Key::F19,
        KeyCode::F20 => Key::F20,
        KeyCode::F21 => Key::F21,
        KeyCode::F22 => Key::F22,
        KeyCode::F23 => Key::F23,
        KeyCode::F24 => Key::F24,
        KeyCode::F25 => Key::F25,
        KeyCode::F26 => Key::F26,
        KeyCode::F27 => Key::F27,
        KeyCode::F28 => Key::F28,
        KeyCode::F29 => Key::F29,
        KeyCode::F30 => Key::F30,
        KeyCode::F31 => Key::F31,
        KeyCode::F32 => Key::F32,
        KeyCode::F33 => Key::F33,
        KeyCode::F34 => Key::F34,
        KeyCode::F35 => Key::F35,
        KeyCode::BrowserBack => Key::BrowserBack,
        KeyCode::ShiftLeft => Key::ShiftLeft,
        KeyCode::ShiftRight => Key::ShiftRight,
        KeyCode::ControlLeft => Key::ControlLeft,
        KeyCode::ControlRight => Key::ControlRight,
        KeyCode::AltLeft => Key::AltLeft,
        KeyCode::AltRight => Key::AltRight,
        KeyCode::SuperLeft => Key::SuperLeft,
        KeyCode::SuperRight => Key::SuperRight,
        KeyCode::IntlBackslash => Key::IntlBackslash,
    }
}

/// The modifiers held for a press, as a chord names them. Ctrl counts only
/// where it is not the command key: on a Mac, or with ⌘ as well. ⌘ alone
/// (`mac_cmd` without `command`, which egui-winit never sends) is still Cmd.
pub(in crate::app) const fn mods_from_egui(m: Modifiers) -> Mods {
    let mut out = Mods::NONE;
    if m.command || m.mac_cmd {
        out = out.with(Mods::CMD);
    }
    if m.ctrl && (m.mac_cmd || !m.command) {
        out = out.with(Mods::CTRL);
    }
    if m.alt {
        out = out.with(Mods::ALT);
    }
    if m.shift {
        out = out.with(Mods::SHIFT);
    }
    out
}

/// The press `event` is, if it is one; it counts as the first of its kind.
pub(in crate::app) fn press_from_egui(event: &egui::Event) -> Option<Press> {
    match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } => Some(Press::new(
            key_from_egui(*key),
            physical_key.map(key_from_egui),
            mods_from_egui(*modifiers),
            *repeat,
        )),
        _ => None,
    }
}

/// The presses taken in the pass `pass`, and those left to a binding of
/// higher precedence (by its address).
#[derive(Clone, Default)]
struct Taken {
    pass: u64,
    presses: Vec<Press>,
    reserved: Vec<(Press, usize)>,
    /// Preferences is waiting for a key to bind: no binding takes any.
    capturing: bool,
    /// The chords the macOS menu takes before egui sees them.
    menu: Vec<Chord>,
}

/// A binding's identity: bindings are statics.
fn address(binding: &Binding) -> usize {
    std::ptr::from_ref(binding) as usize
}

/// What becomes of a press a binding matches.
enum Verdict<'b> {
    Run,
    /// Left to a binding of higher precedence, which may take it later.
    Leave,
    /// Two bindings of the highest precedence that can take it have it: neither
    /// runs, nor anything below them.
    Conflict(&'b Binding, &'b Binding),
}

fn taken_id() -> egui::Id {
    egui::Id::new("keymap-taken-presses")
}
fn effective_id() -> egui::Id {
    egui::Id::new("keymap-effective")
}
fn live_id() -> egui::Id {
    egui::Id::new("keymap-live")
}
fn reports_id() -> egui::Id {
    egui::Id::new("keymap-conflicts")
}

/// The frame's key presses, for the handlers to take.
///
/// It reads the context's input as it is when asked, so a press a widget has
/// already consumed (a text field's, a dialog's Enter) is not offered. What has
/// been taken is kept in the context's memory for the pass: the handlers that
/// read keys are on `Editor`, the Library and the message line, and a test may
/// run one of them alone. So are the chords in effect, which
/// [`FrameKeys::begin`] puts there: the defaults until it has run. Nothing here
/// holds egui's lock while a command runs.
#[derive(Clone)]
pub(in crate::app) struct FrameKeys<'a> {
    ctx: &'a egui::Context,
    map: Arc<Effective>,
}

impl<'a> FrameKeys<'a> {
    pub(in crate::app) fn of(ctx: &'a egui::Context) -> Self {
        let map = ctx
            .data(|d| d.get_temp::<Arc<Effective>>(effective_id()))
            .unwrap_or_default();
        Self { ctx, map }
    }
    /// `map`'s chords, before the frame begins: for reading the raw input in
    /// `raw_input_hook` with [`Self::has_chord`].
    pub(in crate::app) fn before_frame(ctx: &'a egui::Context, map: Arc<Effective>) -> Self {
        Self { ctx, map }
    }
    /// Starts the frame with `map`'s chords in effect: nothing taken yet,
    /// and no context known to be active until [`Self::set_live`].
    pub(in crate::app) fn begin(ctx: &'a egui::Context, map: Arc<Effective>) -> Self {
        ctx.data_mut(|d| {
            d.insert_temp(effective_id(), map.clone());
            d.remove::<Live>(live_id());
        });
        let keys = Self { ctx, map };
        keys.set_taken(Vec::new());
        keys
    }
    /// The contexts active from now on, until the editor says otherwise. A
    /// user's chord defers to a binding of higher precedence, or conflicts
    /// with one of the same, only in an active context.
    pub(in crate::app) fn set_live(&self, live: Live) {
        self.ctx.data_mut(|d| d.insert_temp(live_id(), live));
    }
    /// While `on`, no binding sees a press, so a key pressed for Preferences
    /// to bind runs nothing; [`Self::capture`] hands it over instead.
    pub(in crate::app) fn set_capturing(&self, on: bool) {
        let mut state = self.state();
        state.capturing = on;
        self.set_state(state);
    }
    /// The chords the installed macOS menu's enabled items take: no binding
    /// takes a press of one, which AppKit has already run.
    #[cfg_attr(
        not(any(target_os = "macos", test)),
        allow(dead_code, reason = "the macOS menu's alone")
    )]
    pub(in crate::app) fn set_menu_chords(&self, chords: Vec<Chord>) {
        let mut state = self.state();
        state.menu = chords;
        self.set_state(state);
    }
    /// The first press of a key that isn't a modifier, which Preferences
    /// binds, out of egui's input so nothing else sees it. A modifier pressed
    /// alone (egui-winit sends Shift, Control, Alt and Super as keys of their
    /// own) is left, and the capture waits for the key it is held with.
    pub(in crate::app) fn capture(&self) -> Option<Press> {
        let press = self
            .read()
            .into_iter()
            .find(|p| !p.repeat && !is_modifier(p.key))?;
        self.remove_press(&press);
        Some(press)
    }
    /// The messages about conflicting chords since the last call: one for
    /// each press that ran neither of two commands.
    pub(in crate::app) fn take_reports(&self) -> Vec<String> {
        self.ctx
            .data_mut(|d| d.remove_temp::<Vec<String>>(reports_id()))
            .unwrap_or_default()
    }

    /// `binding`'s chords in effect: the user's for its command, or its defaults.
    pub(in crate::app) fn chords_of<'b>(&'b self, binding: &'b Binding) -> Cow<'b, [Default]> {
        self.map.defaults_of(binding)
    }
    /// Whether `press` is one of `binding`'s chords in effect, and still to be
    /// taken: for a handler that walks [`Self::presses`] and takes the press
    /// it acts on.
    pub(in crate::app) fn is(&self, press: &Press, binding: &Binding) -> bool {
        matches_any(&self.chords_of(binding), press, binding.variants) && self.runs(press, binding)
    }
    /// Whether `press` is one of `binding`'s chords in effect, `free`
    /// modifiers aside as well as its variants, whatever its repeats and
    /// whoever takes it: for a handler that gives way to another's key.
    pub(in crate::app) fn has_chord(&self, press: &Press, binding: &Binding, free: Mods) -> bool {
        self.chords_of(binding).iter().any(|d| {
            d.takes_key(
                press.key,
                press.physical,
                press.mods,
                binding.variants.with(free),
            )
        })
    }

    /// The first press, in the binding's chord order, that `binding` matches
    /// and no handler has taken: taken now, and gone from egui's input as well
    /// when the binding consumes. Its modifiers.
    pub(in crate::app) fn take(&self, binding: &Binding) -> Option<Mods> {
        let open = self.presses();
        let chords = self.chords_of(binding);
        let (default, press) = chords.iter().find_map(|d| {
            open.iter()
                .find(|p| d.matches(p, binding.variants) && self.runs(p, binding))
                .map(|p| (d, *p))
        })?;
        let mut taken = match binding.per_frame {
            PerFrame::Each => vec![press],
            // Each further press goes through the same arbitration as the
            // first: a press reserved for, or owned by, another binding stays
            // theirs, and a conflict is reported and runs neither.
            PerFrame::Once => open
                .iter()
                .filter(|p| {
                    **p == press
                        || (matches_any(&chords, p, binding.variants) && self.runs(p, binding))
                })
                .copied()
                .collect(),
        };
        let mut all = self.taken();
        all.append(&mut taken);
        self.set_taken(all);
        if binding.consumes {
            // Every press of this chord, repeats included, as `consume_key`
            // takes every press its pattern matches.
            self.remove(|p| default.takes_key(p.key, p.physical, p.mods, binding.variants));
        }
        Some(press.mods)
    }
    /// The first of `bindings`, in their order, with a press to take, as a
    /// chain of `if`s over them: its index and the press's modifiers.
    pub(in crate::app) fn take_any(&self, bindings: &[&Binding]) -> Option<(usize, Mods)> {
        bindings
            .iter()
            .enumerate()
            .find_map(|(i, b)| self.take(b).map(|m| (i, m)))
    }
    /// The frame's first press, in the order the keys came, that one of
    /// `bindings` matches: taken by the first binding that does. That
    /// binding's index and the press's modifiers. For a key whose modifiers
    /// pick the command (Y, Option+Y and Shift+Y), as one read of the key.
    pub(in crate::app) fn take_first(&self, bindings: &[&Binding]) -> Option<(usize, Mods)> {
        let (index, press) = self.presses().into_iter().find_map(|p| {
            bindings
                .iter()
                .position(|b| self.is(&p, b))
                .map(|index| (index, p))
        })?;
        debug_assert!(
            !bindings[index].consumes && bindings[index].per_frame == PerFrame::Each,
            "take_first is for bindings that take one press and leave it in the input"
        );
        self.take_press(&press);
        Some((index, press.mods))
    }

    /// Whether `binding`, which matches `press`, runs it, by the user's chords'
    /// precedence. Among the bindings that can take the press now (their
    /// context active, none of their guards holding), the highest level
    /// owns it: a lower binding leaves it, and it is reserved for that owner
    /// alone. Two commands on that level that both have it conflict: neither
    /// runs, the press is taken, and it is reported. On the number row, a
    /// binding of the digit comes before one of the symbol the key types.
    /// Only where the user's chords are involved: the defaults keep their
    /// explicit order.
    fn runs(&self, press: &Press, binding: &Binding) -> bool {
        match self.verdict(press, binding) {
            Verdict::Run => true,
            Verdict::Leave => false,
            Verdict::Conflict(a, b) => {
                self.take_press(press);
                let chord = self
                    .chords_of(binding)
                    .iter()
                    .find(|d| d.matches(press, binding.variants))
                    .map(Default::label)
                    .unwrap_or_default();
                let title =
                    |b: &Binding| self.map.command(b.command).map_or(b.command, |c| c.title);
                let report = format!(
                    "{chord} is the key of both \u{201c}{}\u{201d} and \u{201c}{}\u{201d}, so neither ran. \
                     Change one in Preferences > Shortcuts.",
                    title(a),
                    title(b)
                );
                self.ctx.data_mut(|d| {
                    d.get_temp_mut_or_default::<Vec<String>>(reports_id())
                        .push(report)
                });
                false
            }
        }
    }
    fn verdict<'b>(&self, press: &Press, binding: &'b Binding) -> Verdict<'b> {
        let state = self.state();
        // Taken by a conflict earlier in a handler's walk of the presses.
        if state.presses.contains(press) {
            return Verdict::Leave;
        }
        if let Some((_, owner)) = state.reserved.iter().find(|(p, _)| p == press) {
            return if *owner == address(binding) {
                Verdict::Run
            } else {
                Verdict::Leave
            };
        }
        if self.map.is_default() {
            return Verdict::Run;
        }
        let Some(live) = self.ctx.data(|d| d.get_temp::<Live>(live_id())) else {
            return Verdict::Run;
        };
        let Some(mine) = reading(&self.chords_of(binding), press, binding.variants) else {
            return Verdict::Run;
        };
        let mut rivals: Vec<(&'static Binding, Reading)> = self
            .map
            .bindings()
            .filter(|other| {
                other.command != binding.command
                    && live.runs(other)
                    && other.context.overlaps(binding.context)
            })
            .filter_map(|other| {
                reading(&self.chords_of(other), press, other.variants).map(|r| (other, r))
            })
            .collect();
        let users = self.map.chosen(binding.command)
            || rivals.iter().any(|(o, _)| self.map.chosen(o.command));
        if !users {
            return Verdict::Run;
        }
        // The number row's digit comes first.
        let outranked = match mine {
            Reading::Digit => {
                rivals.retain(|(_, r)| *r != Reading::Symbol);
                false
            }
            Reading::Symbol if rivals.iter().any(|(_, r)| *r == Reading::Digit) => {
                rivals.retain(|(_, r)| *r == Reading::Digit);
                true
            }
            _ => false,
        };
        let level = rules::level(binding.context);
        let top = rivals.iter().map(|(o, _)| rules::level(o.context)).max();
        match top {
            Some(top) if outranked || top > level => {
                let owners: Vec<&'static Binding> = rivals
                    .iter()
                    .map(|(o, _)| *o)
                    .filter(|o| rules::level(o.context) == top)
                    .collect();
                let owner = owners[0];
                if let Some(other) = owners.iter().find(|o| o.command != owner.command) {
                    return Verdict::Conflict(owner, other);
                }
                let mut state = state;
                state.reserved.push((*press, address(owner)));
                self.set_state(state);
                Verdict::Leave
            }
            _ => match rivals
                .iter()
                .find(|(o, _)| rules::level(o.context) == level)
            {
                Some((other, _)) => Verdict::Conflict(binding, other),
                None => Verdict::Run,
            },
        }
    }

    /// The presses no handler has taken yet, in the order they came, for a
    /// handler that walks them as the views' key loops do.
    pub(in crate::app) fn presses(&self) -> Vec<Press> {
        let state = self.state();
        if state.capturing {
            return Vec::new();
        }
        let menu = |p: &Press| {
            let key = crate::app::shell::key_match::shortcut_key(p.key, p.physical);
            state.menu.iter().any(|c| c.key == key && c.mods == p.mods)
        };
        self.read()
            .into_iter()
            .filter(|p| !state.presses.contains(p) && !menu(p))
            .collect()
    }
    /// Whether `press` is a tap of Space alone for the views that read it in
    /// place ([`rules::FIXED_KEYS`]): its first press, not a repeat, and not
    /// while a control holds the focus, which Space presses.
    pub(in crate::app) fn is_space(&self, press: &Press) -> bool {
        press.key == KeyCode::Space
            && !press.repeat
            && press.mods == Mods::NONE
            && !self.ctx.memory(|m| m.focused().is_some())
    }
    /// Takes `press`, one of [`Self::presses`], for a command.
    pub(in crate::app) fn take_press(&self, press: &Press) {
        let mut taken = self.taken();
        if !taken.contains(press) {
            taken.push(*press);
            self.set_taken(taken);
        }
    }
    /// Takes `press` out of egui's input, that one event alone, so no widget
    /// drawn after sees it either.
    pub(in crate::app) fn remove_press(&self, press: &Press) {
        self.remove(|p| p == press);
    }

    /// Every key press in the input now, numbered among identical ones.
    fn read(&self) -> Vec<Press> {
        self.ctx
            .input(|i| number(i.events.iter().filter_map(press_from_egui)))
    }
    fn state(&self) -> Taken {
        let pass = self.ctx.cumulative_pass_nr();
        self.ctx
            .data(|d| d.get_temp::<Taken>(taken_id()))
            .filter(|t| t.pass == pass)
            .unwrap_or(Taken {
                pass,
                ..Taken::default()
            })
    }
    fn set_state(&self, state: Taken) {
        self.ctx.data_mut(|d| d.insert_temp(taken_id(), state));
    }
    fn taken(&self) -> Vec<Press> {
        self.state().presses
    }
    fn set_taken(&self, presses: Vec<Press>) {
        let mut state = self.state();
        state.presses = presses;
        self.set_state(state);
    }
    /// Takes the presses `gone` picks out of egui's input. The presses left
    /// keep whether they were taken, numbered again among identical ones.
    fn remove(&self, gone: impl Fn(&Press) -> bool) {
        let before = self.read();
        let state = self.state();
        let keep: Vec<bool> = before.iter().map(|p| !gone(p)).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        self.ctx.input_mut(|i| {
            let mut at = 0;
            i.events.retain(|e| {
                if press_from_egui(e).is_none() {
                    return true;
                }
                at += 1;
                keep[at - 1]
            });
        });
        let left = number(
            before
                .iter()
                .zip(&keep)
                .filter(|(_, k)| **k)
                .map(|(p, _)| *p),
        );
        let kept = || before.iter().zip(&keep).filter(|(_, k)| **k).zip(&left);
        let presses = kept()
            .filter(|((p, _), _)| state.presses.contains(p))
            .map(|(_, renumbered)| *renumbered)
            .collect();
        let reserved = kept()
            .filter_map(|((p, _), renumbered)| {
                state
                    .reserved
                    .iter()
                    .find(|(r, _)| r == p)
                    .map(|(_, owner)| (*renumbered, *owner))
            })
            .collect();
        self.set_state(Taken {
            pass: state.pass,
            presses,
            reserved,
            capturing: state.capturing,
            menu: state.menu,
        });
    }
}

/// `presses` with each numbered among the identical ones before it.
fn number(presses: impl Iterator<Item = Press>) -> Vec<Press> {
    let mut out: Vec<Press> = Vec::new();
    for mut p in presses {
        p.occurrence = out.iter().filter(|q| q.same_keys(&p)).count();
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell::keymap::Context;
    use eframe::egui::{Event, Key, Modifiers, RawInput};

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }
    fn repeat(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: true,
            modifiers,
        }
    }
    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame<R>(
        ctx: &egui::Context,
        events: Vec<Event>,
        body: impl FnOnce(&egui::Context) -> R,
    ) -> R {
        let mut out = None;
        let mut body = Some(body);
        let mut output = ctx.run_ui(
            RawInput {
                events,
                ..RawInput::default()
            },
            |ui| out = Some((body.take().expect("one pass"))(ui.ctx())),
        );
        output.textures_delta.clear();
        out.expect("the frame ran")
    }

    fn key_events(ctx: &egui::Context) -> Vec<Event> {
        ctx.input(|i| {
            i.events
                .iter()
                .filter(|e| matches!(e, Event::Key { .. }))
                .cloned()
                .collect()
        })
    }

    static F: Binding = Binding::new(
        "chrome",
        Context::Everywhere,
        &[Default::new(&[KeyCode::F], Mods::NONE).once_per_press()],
    );
    static F_ONCE: Binding = Binding::new(
        "chrome",
        Context::Everywhere,
        &[Default::new(&[KeyCode::F], Mods::NONE).once_per_press()],
    )
    .once();
    static ANY_F: Binding = Binding::new(
        "chrome",
        Context::Everywhere,
        &[Default::new(&[KeyCode::F], Mods::NONE)],
    );
    static TAB: Binding = Binding::new(
        "panels:sides",
        Context::Everywhere,
        &[Default::new(&[KeyCode::Tab], Mods::NONE)],
    )
    .consuming();
    static SHIFT_TAB: Binding = Binding::new(
        "panels:all",
        Context::Everywhere,
        &[Default::new(&[KeyCode::Tab], Mods::SHIFT)],
    )
    .consuming();
    static Y: Binding = Binding::new(
        "before_after:left_right",
        Context::Develop,
        &[Default::new(&[KeyCode::Y], Mods::NONE)],
    );
    static SHIFT_Y: Binding = Binding::new(
        "before_after:split",
        Context::Develop,
        &[Default::new(&[KeyCode::Y], Mods::SHIFT)],
    );
    static REDO: Binding = Binding::new(
        "redo",
        Context::Library,
        &[
            Default::new(&[KeyCode::Z], Mods::CMD.with(Mods::SHIFT)),
            Default::new(&[KeyCode::Y], Mods::CMD),
        ],
    )
    .consuming();
    static RATE_UP: Binding = Binding::new(
        "rating:raise",
        Context::Everywhere,
        &[Default::new(
            &[KeyCode::CloseBracket, KeyCode::CloseCurlyBracket],
            Mods::NONE,
        )
        .rejecting(Mods::ALT)],
    )
    .variant(Mods::SHIFT);

    #[test]
    fn key_code_matches_egui_key_exhaustively() {
        assert_eq!(KeyCode::ALL.len(), Key::ALL.len());
        for &ek in Key::ALL {
            let kc = key_from_egui(ek);
            assert_eq!(key_to_egui(kc), ek, "{ek:?}");
            assert_eq!(kc.name(), ek.name(), "name for {ek:?}");
            assert_eq!(
                kc.symbol_or_name(),
                ek.symbol_or_name(),
                "symbol_or_name for {ek:?}"
            );
            assert_eq!(KeyCode::from_name(ek.name()), Some(kc), "from_name({ek:?})");
            assert_eq!(
                KeyCode::from_name(ek.symbol_or_name()),
                Some(kc),
                "from_name(symbol) for {ek:?}"
            );
            assert_eq!(format!("{kc:?}"), format!("{ek:?}"), "Debug for {ek:?}");
        }
    }

    #[test]
    fn a_press_holds_ctrl_only_where_it_is_not_the_command_key() {
        // Off the Mac egui-winit sets both for Ctrl.
        assert_eq!(
            mods_from_egui(Modifiers::CTRL | Modifiers::COMMAND),
            Mods::CMD
        );
        // A Mac's Cmd, Control, and both.
        assert_eq!(
            mods_from_egui(Modifiers::MAC_CMD | Modifiers::COMMAND),
            Mods::CMD
        );
        assert_eq!(mods_from_egui(Modifiers::CTRL), Mods::CTRL);
        assert_eq!(
            mods_from_egui(Modifiers::MAC_CMD | Modifiers::COMMAND | Modifiers::CTRL),
            Mods::CMD.with(Mods::CTRL)
        );
        assert_eq!(
            mods_from_egui(Modifiers::ALT | Modifiers::SHIFT),
            Mods::ALT.with(Mods::SHIFT)
        );
    }

    #[test]
    fn a_press_runs_one_command() {
        let ctx = egui::Context::default();
        let (first, second) = frame(&ctx, vec![press(Key::F, Modifiers::NONE)], |ctx| {
            let keys = FrameKeys::of(ctx);
            (keys.take(&F), keys.take(&ANY_F))
        });
        assert_eq!(first, Some(Mods::NONE));
        assert_eq!(second, None, "the press was taken");
        // Taking leaves the press in egui's input for the widgets.
        let left = frame(&ctx, vec![press(Key::F, Modifiers::NONE)], |ctx| {
            FrameKeys::of(ctx).take(&F);
            key_events(ctx)
        });
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn each_pass_starts_with_nothing_taken() {
        let ctx = egui::Context::default();
        for _ in 0..2 {
            // Released, or egui counts the next frame's press as a repeat.
            let events = vec![press(Key::F, Modifiers::NONE), release(Key::F)];
            let taken = frame(&ctx, events, |ctx| FrameKeys::of(ctx).take(&F));
            assert!(taken.is_some());
        }
        let after_begin = frame(&ctx, vec![press(Key::F, Modifiers::NONE)], |ctx| {
            let keys = FrameKeys::of(ctx);
            keys.take(&F);
            let keys = FrameKeys::begin(ctx, std::sync::Arc::default());
            keys.take(&F)
        });
        assert!(after_begin.is_some(), "begin starts the frame afresh");
    }

    #[test]
    fn a_press_a_widget_consumed_is_not_offered() {
        let ctx = egui::Context::default();
        let taken = frame(&ctx, vec![press(Key::Tab, Modifiers::NONE)], |ctx| {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
            FrameKeys::of(ctx).take(&TAB)
        });
        assert_eq!(taken, None);
    }

    #[test]
    fn a_consuming_binding_takes_out_every_press_of_its_chord() {
        let events = vec![
            press(Key::Tab, Modifiers::ALT),
            repeat(Key::Tab, Modifiers::NONE),
            press(Key::Tab, Modifiers::COMMAND),
            press(Key::Tab, Modifiers::SHIFT),
            release(Key::Tab),
            press(Key::F, Modifiers::NONE),
            press(Key::Tab, Modifiers::NONE),
        ];
        let ctx = egui::Context::default();
        let (taken, left) = frame(&ctx, events, |ctx| {
            (FrameKeys::of(ctx).take(&TAB), key_events(ctx))
        });
        assert_eq!(taken, Some(Mods::NONE), "the first press it matches");
        let left: Vec<(Key, bool, Modifiers)> = left
            .iter()
            .filter_map(|e| match e {
                Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => Some((*key, *pressed, *modifiers)),
                _ => None,
            })
            .collect();
        assert_eq!(
            left,
            vec![
                (Key::Tab, true, Modifiers::ALT),
                (Key::Tab, true, Modifiers::COMMAND),
                (Key::Tab, true, Modifiers::SHIFT),
                (Key::Tab, false, Modifiers::NONE),
                (Key::F, true, Modifiers::NONE),
            ]
        );
        let left = frame(
            &egui::Context::default(),
            vec![press(Key::Tab, Modifiers::COMMAND)],
            |ctx| {
                assert_eq!(FrameKeys::of(ctx).take(&TAB), None);
                key_events(ctx)
            },
        );
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn chords_are_tried_in_order_as_a_consume_key_chain() {
        let ctx = egui::Context::default();
        let (taken, left) = frame(
            &ctx,
            vec![
                press(Key::Y, Modifiers::COMMAND),
                press(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT),
            ],
            |ctx| (FrameKeys::of(ctx).take(&REDO), key_events(ctx)),
        );
        assert_eq!(taken, Some(Mods::CMD.with(Mods::SHIFT)));
        assert_eq!(left, vec![press(Key::Y, Modifiers::COMMAND)]);
    }

    #[test]
    fn once_takes_every_press_and_acts_once() {
        let ctx = egui::Context::default();
        let two = || {
            vec![
                press(Key::F, Modifiers::NONE),
                release(Key::F),
                press(Key::F, Modifiers::NONE),
            ]
        };
        let (once, again) = frame(&ctx, two(), |ctx| {
            let keys = FrameKeys::of(ctx);
            (keys.take(&F_ONCE), keys.take(&F))
        });
        assert!(once.is_some());
        assert_eq!(again, None, "both presses went to the one command");
        let (each, again) = frame(&egui::Context::default(), two(), |ctx| {
            let keys = FrameKeys::of(ctx);
            (keys.take(&F), keys.take(&F))
        });
        assert!(each.is_some());
        assert!(again.is_some(), "the second press is still there");
    }

    #[test]
    fn take_any_goes_by_binding_order_and_take_first_by_event_order() {
        let ctx = egui::Context::default();
        let events = || {
            vec![
                press(Key::Tab, Modifiers::NONE),
                press(Key::Tab, Modifiers::SHIFT),
            ]
        };
        let any = frame(&ctx, events(), |ctx| {
            FrameKeys::of(ctx).take_any(&[&SHIFT_TAB, &TAB])
        });
        assert_eq!(any, Some((0, Mods::SHIFT)));

        let ys = || {
            vec![
                press(Key::Y, Modifiers::SHIFT),
                press(Key::Y, Modifiers::NONE),
            ]
        };
        let (first, rest, rest_is_y) = frame(&ctx, ys(), |ctx| {
            let keys = FrameKeys::of(ctx);
            let first = keys.take_first(&[&Y, &SHIFT_Y]);
            let rest = keys.presses();
            let rest_is_y = rest.iter().all(|p| keys.is(p, &Y));
            (first, rest, rest_is_y)
        });
        assert_eq!(first, Some((1, Mods::SHIFT)), "the first press decides");
        assert_eq!(rest.len(), 1, "the other press is left");
        assert!(rest_is_y);
    }

    #[test]
    fn identical_presses_are_told_apart() {
        let ctx = egui::Context::default();
        let three = vec![
            press(Key::F, Modifiers::NONE),
            press(Key::F, Modifiers::NONE),
            press(Key::F, Modifiers::NONE),
        ];
        frame(&ctx, three, |ctx| {
            let keys = FrameKeys::of(ctx);
            assert!(keys.take(&F).is_some());
            assert_eq!(keys.presses().len(), 2);
            let [second, third] = keys.presses()[..] else {
                panic!("two presses left");
            };
            keys.take_press(&third);
            keys.remove_press(&second);
            assert!(keys.presses().is_empty(), "the third stays taken");
            assert_eq!(key_events(ctx).len(), 2);
            assert_eq!(keys.take(&F), None);
        });
    }

    #[test]
    fn the_users_chords_replace_a_commands_defaults() {
        let user = [("chrome", vec![Chord::new(KeyCode::G, Mods::CMD)])]
            .into_iter()
            .collect();
        let map = std::sync::Arc::new(Effective::new(user));
        let ctx = egui::Context::default();
        let (f, g) = frame(
            &ctx,
            vec![
                press(Key::F, Modifiers::NONE),
                press(Key::G, Modifiers::COMMAND),
                release(Key::F),
                release(Key::G),
            ],
            |ctx| {
                let keys = FrameKeys::begin(ctx, map.clone());
                let g = keys.take(&F);
                (keys.presses(), g)
            },
        );
        assert_eq!(g, Some(Mods::CMD), "Cmd+G runs it");
        assert_eq!(f.len(), 1, "F is no longer its key");
        assert_eq!(f[0].key, KeyCode::F);
        let later = frame(
            &ctx,
            vec![press(Key::G, Modifiers::COMMAND), release(Key::G)],
            |ctx| {
                FrameKeys::begin(ctx, map.clone());
                FrameKeys::of(ctx).take(&F)
            },
        );
        assert_eq!(later, Some(Mods::CMD));
        assert!(map.defaults_of(&F).iter().all(|d| !d.repeats));
        assert!(map.defaults_of(&ANY_F).iter().all(|d| d.repeats));
    }

    #[test]
    fn a_users_chord_on_a_punctuation_key_reads_as_the_binding_does() {
        let user = [(
            "rating:raise",
            vec![Chord::new(KeyCode::Period, Mods::NONE)],
        )]
        .into_iter()
        .collect();
        let map = std::sync::Arc::new(Effective::new(user));
        let ctx = egui::Context::default();
        let taken = frame(
            &ctx,
            vec![
                press(Key::Period, Modifiers::ALT),
                press(Key::Period, Modifiers::SHIFT),
            ],
            |ctx| FrameKeys::begin(ctx, map.clone()).take(&RATE_UP),
        );
        assert_eq!(taken, Some(Mods::SHIFT), "Shift, the variant, is passed on");
    }

    #[test]
    fn a_press_two_commands_share_is_reported_once_and_runs_neither() {
        use crate::app::shell::commands::registry::bindings as b;
        let f9 = Chord::new(KeyCode::F9, Mods::NONE);
        let map = std::sync::Arc::new(Effective::new(
            [("grid:cell_style", vec![f9]), ("library:compare", vec![f9])]
                .into_iter()
                .collect(),
        ));
        let ctx = egui::Context::default();
        let (ran, reports) = frame(&ctx, vec![press(Key::F9, Modifiers::NONE)], |ctx| {
            let keys = FrameKeys::begin(ctx, map.clone());
            keys.set_live(Live::new(vec![
                Context::Everywhere,
                Context::Library,
                Context::Grid,
            ]));
            let presses = keys.presses();
            let ran: Vec<&str> = [&b::GRID_COMPARE, &b::GRID_CELL_STYLE, &b::GRID_SURVEY]
                .iter()
                .filter(|binding| presses.iter().any(|p| keys.is(p, binding)))
                .map(|binding| binding.command)
                .collect();
            (ran, keys.take_reports())
        });
        assert_eq!(ran, Vec::<&str>::new());
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(
            reports[0].starts_with("F9 is the key of both"),
            "{reports:?}"
        );
    }

    #[test]
    fn a_binding_that_acts_once_takes_its_other_presses_by_precedence_too() {
        use crate::app::shell::commands::registry::bindings as b;
        let x = Chord::new(KeyCode::X, Mods::NONE);
        let map = std::sync::Arc::new(Effective::new(
            [
                ("chrome", vec![Chord::new(KeyCode::F9, Mods::NONE), x]),
                ("panels:sides", vec![x]),
            ]
            .into_iter()
            .collect(),
        ));
        let ctx = egui::Context::default();
        let (chrome, sides, reports) = frame(
            &ctx,
            vec![
                press(Key::F9, Modifiers::NONE),
                press(Key::X, Modifiers::NONE),
            ],
            |ctx| {
                let keys = FrameKeys::begin(ctx, map.clone());
                keys.set_live(Live::new(vec![Context::Everywhere, Context::Develop]));
                let chrome = keys.take(&F_ONCE);
                (chrome, keys.take(&b::PANELS_SIDES), keys.take_reports())
            },
        );
        assert_eq!(chrome, Some(Mods::NONE), "F9 runs Chrome");
        assert_eq!(sides, None, "X, shared, runs neither");
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(
            reports[0].starts_with("X is the key of both"),
            "{reports:?}"
        );
    }
}
