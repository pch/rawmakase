//! Shortcuts, bindings, chords and plain key-press matching.
//!
//! Every shortcut is a [`Binding`]: a command in a context, with the chords
//! ([`Default`](struct@Default)s) that run it. A press is a [`Chord`] when its
//! modifiers are the chord's, except the command's variants and, on a
//! punctuation key, Shift and Alt ([`Chord::free`]). The bindings themselves are
//! listed in [`crate::app::shell::commands::registry`], and the UI input
//! adapter (`frame_keys::FrameKeys`) delivers each frame's presses to handlers
//! while consulting [`arbitrate`] for precedence and conflicts.

pub use chord::{Chord, Mods};
pub use effective::Effective;
pub use key::KeyCode;

pub mod chord;
pub mod conflicts;
mod effective;
pub mod file;
pub mod key;
#[cfg(test)]
mod owner_tests;
pub mod rules;
#[cfg(test)]
mod tests;

/// How a [`Default`](struct@Default)'s keys are compared with a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMatch {
    /// By what the key types, with the number row by its place
    /// ([`crate::app::shell::key_match::shortcut_key`]).
    Typed,
    /// By the logical key reported by the platform, as `consume_key` and the
    /// views' key loops compare.
    Logical,
    /// By the key's place on the keyboard, or the typed key when the place is
    /// unknown: the Basic panel's keys, which Lightroom places.
    Place,
}

impl KeyMatch {
    /// How a user's chord on `key` is matched for a binding whose chords
    /// `template` stands for: the Basic panel's keys by their place; a digit
    /// by the number row's place, so AZERTY's digit row still reaches it;
    /// anything else by what it types, so German Cmd+Shift+7 (`/`) is the
    /// user's Cmd+/ as it is the default's. Where a press could be either, a
    /// binding of its digit wins.
    fn for_user(template: Option<&Default>, key: KeyCode) -> Self {
        match template.map(|t| t.matching) {
            Some(Self::Place) => Self::Place,
            _ if crate::app::shell::key_match::is_digit(key) => Self::Typed,
            _ => Self::Logical,
        }
    }
}

/// The platforms a [`Default`](struct@Default) exists on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    All,
    /// Not on macOS, where Cmd+Shift+Z alone redoes.
    NotMacos,
}

/// The chords a binding runs on by default: each of `keys` with exactly
/// `mods` held, the binding's variants and the punctuation rule aside
/// ([`Chord::free`]).
#[derive(Clone, Copy)]
pub struct Default {
    /// The key and its aliases: `{` beside `[`, Backspace beside Delete. The
    /// first is the one the card shows.
    pub keys: &'static [KeyCode],
    pub mods: Mods,
    /// Shift or Alt that a press of a punctuation key must not hold, though
    /// layouts that need them to type the symbol would otherwise have them
    /// ignored: the Basic panel's `,` and `.` refuse Shift, and `\` leaves
    /// Shift+`\` to the camera thumbnail.
    pub rejects: Mods,
    pub matching: KeyMatch,
    /// Whether a held key's repeats run it too.
    pub repeats: bool,
    pub platform: Platform,
    /// Whether the reference card shows this chord.
    pub card: bool,
}

impl Default {
    /// `keys` with exactly `mods`, matched logically, with repeats, shown on
    /// the card.
    pub const fn new(keys: &'static [KeyCode], mods: Mods) -> Self {
        Self {
            keys,
            mods,
            rejects: Mods::NONE,
            matching: KeyMatch::Logical,
            repeats: true,
            platform: Platform::All,
            card: true,
        }
    }
    /// Only the first press of a held key, not its repeats.
    pub const fn once_per_press(mut self) -> Self {
        self.repeats = false;
        self
    }
    pub const fn typed(mut self) -> Self {
        self.matching = KeyMatch::Typed;
        self
    }
    pub const fn placed(mut self) -> Self {
        self.matching = KeyMatch::Place;
        self
    }
    pub const fn not_macos(mut self) -> Self {
        self.platform = Platform::NotMacos;
        self
    }
    /// Left off the reference card: an alias, or a key another row shows.
    pub const fn off_card(mut self) -> Self {
        self.card = false;
        self
    }
    /// Refuses `mods` on a punctuation key ([`Default::rejects`]).
    pub const fn rejecting(mut self, mods: Mods) -> Self {
        self.rejects = mods;
        self
    }

    /// A chord of the user's for a binding whose chords `template` stands
    /// for, with the template's repeats and rejected modifiers, on every
    /// platform and on the card. It is matched as the binding's own keys are
    /// ([`KeyMatch::for_user`]).
    pub fn user(chord: Chord, template: Option<&Default>) -> Self {
        Self {
            keys: one_key(chord.key),
            mods: chord.mods,
            rejects: template.map_or(Mods::NONE, |t| t.rejects),
            matching: KeyMatch::for_user(template, chord.key),
            repeats: template.is_none_or(|t| t.repeats),
            platform: Platform::All,
            card: true,
        }
    }

    /// Each key with this chord's modifiers.
    pub fn chords(&self) -> impl Iterator<Item = Chord> + '_ {
        self.keys.iter().map(|k| Chord::new(*k, self.mods))
    }
    /// The chord as the reference card writes it ("Cmd+Shift+E"): its first key's.
    pub fn label(&self) -> String {
        self.chords()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_default()
    }

    fn exists(&self) -> bool {
        self.exists_on(cfg!(target_os = "macos"))
    }
    /// Whether the chord exists on a Mac (`macos`) or elsewhere.
    pub fn exists_on(&self, macos: bool) -> bool {
        match self.platform {
            Platform::All => true,
            Platform::NotMacos => !macos,
        }
    }
    /// The key a press of `key` at `physical` stands for, as this chord reads keys.
    pub fn read_key(&self, key: KeyCode, physical: Option<KeyCode>) -> KeyCode {
        match self.matching {
            KeyMatch::Typed => crate::app::shell::key_match::shortcut_key(key, physical),
            KeyMatch::Logical => key,
            KeyMatch::Place => physical.unwrap_or(key),
        }
    }
    /// Whether a press of `key` at `physical` with `held` is one of these
    /// chords, `variants` being free: repeats aside.
    pub fn takes_key(
        &self,
        key: KeyCode,
        physical: Option<KeyCode>,
        held: Mods,
        variants: Mods,
    ) -> bool {
        let key = self.read_key(key, physical);
        self.exists()
            && self.chords().any(|c| {
                let free = c.free(variants, self.rejects);
                c.accepts(key, held, free)
            })
    }
    /// Whether `press` is one of these chords, `variants` being free.
    pub fn matches(&self, press: &Press, variants: Mods) -> bool {
        press.chosen.is_none()
            && (self.repeats || !press.repeat)
            && self.takes_key(press.key, press.physical, press.mods, variants)
    }
}

/// Where a binding acts. A binding runs only where its handler runs; the
/// context names that place for the registry, Preferences and conflicts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Everywhere,
    /// The Library, whatever its view.
    Library,
    Grid,
    Loupe,
    Compare,
    Survey,
    /// The Library's People view.
    People,
    /// The Library's Loupe and Develop: the zoom keys.
    LoupeZoom,
    /// Every view of photos: the grid, the Loupe, Compare, Survey and Develop.
    /// The magnifier's keys.
    PhotoViews,
    Develop,
    /// Develop while Slider Keys is on: the sliders' keys, over Develop's
    /// and under a tool's.
    SliderKeys,
    Tool(Tool),
    /// The reference card, the one window with keys of its own.
    ShortcutSheet,
}

/// A Develop tool with keys of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Crop,
    Remove,
    RedEye,
    Mask,
    Guided,
}

/// How many of a frame's presses one binding takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerFrame {
    /// The first press not yet taken.
    Each,
    /// Every matching press, acting once: two presses of F in a frame hide the
    /// chrome once.
    Once,
}

/// The states of the window in which a binding's handler doesn't run, beside
/// its context: what each handler checks before it takes its keys. They say
/// which bindings a press can be left to, or conflict with, and when the
/// macOS menu holds a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Guards(u8);

impl Guards {
    pub const NONE: Self = Self(0);
    /// A text field has the keys.
    pub const TYPING: Self = Self(1);
    /// A menu or popup is open.
    pub const POPUP: Self = Self(2);
    /// A control or field has the keyboard focus.
    pub const FOCUS: Self = Self(4);
    /// A file dialog or a Sync runs.
    pub const BUSY: Self = Self(8);
    /// A window over the workspace (Preferences, the reference card, a dialog).
    pub const MODAL: Self = Self(16);

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    /// Whether any state of `other` is one of these.
    pub const fn meets(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// A command's keys in one context.
pub struct Binding {
    /// The command's id in [`crate::app::shell::commands::registry::COMMANDS`].
    pub command: &'static str,
    pub context: Context,
    /// Tried in order: the first chord with a press not yet taken wins, as a
    /// chain of `consume_key` calls tries its patterns.
    pub defaults: &'static [Default],
    /// The modifiers passed to the command rather than matched: Shift goes on
    /// to the next photo after a rating, extends the Grid's selection, or
    /// feathers a brush; Shift and Alt pick a Basic slider's step.
    pub variants: Mods,
    /// Whether a press this binding takes leaves the UI's input queue so no
    /// widget sees it either.
    pub consumes: bool,
    pub per_frame: PerFrame,
    /// When its handler doesn't run. By default: while typing, while busy and
    /// behind a window, and in a Library view with a menu open too; nothing
    /// stops the reference card's keys, which only run while it is open.
    pub guards: Guards,
}

impl Binding {
    pub const fn new(
        command: &'static str,
        context: Context,
        defaults: &'static [Default],
    ) -> Self {
        let usual = Guards::TYPING.with(Guards::BUSY).with(Guards::MODAL);
        Self {
            command,
            context,
            defaults,
            variants: Mods::NONE,
            consumes: false,
            per_frame: PerFrame::Each,
            guards: match context {
                Context::ShortcutSheet => Guards::NONE,
                Context::Grid | Context::Loupe | Context::Compare | Context::Survey => {
                    usual.with(Guards::POPUP)
                }
                _ => usual,
            },
        }
    }
    /// Runs except in the states `guards` names, instead of the usual ones.
    pub const fn guarded(mut self, guards: Guards) -> Self {
        self.guards = guards;
        self
    }
    pub const fn consuming(mut self) -> Self {
        self.consumes = true;
        self
    }
    pub const fn once(mut self) -> Self {
        self.per_frame = PerFrame::Once;
        self
    }
    /// Passes `mods` to the command ([`Binding::variants`]).
    pub const fn variant(mut self, mods: Mods) -> Self {
        self.variants = mods;
        self
    }
    /// Whether `press` is one of this binding's default chords.
    #[cfg_attr(not(test), allow(dead_code, reason = "the tests read defaults alone"))]
    pub fn matches(&self, press: &Press) -> bool {
        matches_any(self.defaults, press, self.variants)
    }
}

pub fn matches_any(defaults: &[Default], press: &Press, variants: Mods) -> bool {
    defaults.iter().any(|d| d.matches(press, variants))
}

/// The one key of a user's chord, as the `'static` slice a [`Default`](struct@Default) holds.
pub fn one_key(key: KeyCode) -> &'static [KeyCode] {
    let at = KeyCode::ALL
        .iter()
        .position(|k| *k == key)
        .expect("every key code is in KeyCode::ALL");
    std::slice::from_ref(&KeyCode::ALL[at])
}

/// A key press in this frame, with the modifiers held for it: a quick
/// Cmd+Shift+R can release both before the frame ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub key: KeyCode,
    pub physical: Option<KeyCode>,
    pub mods: Mods,
    pub repeat: bool,
    /// Which of the frame's identical presses this is: input events carry no
    /// identity of their own.
    pub occurrence: usize,
    /// The command chosen from the macOS menu, for a press no key made: its
    /// bindings alone take it, as though their key was pressed.
    pub chosen: Option<&'static str>,
}

impl Press {
    pub const fn new(key: KeyCode, physical: Option<KeyCode>, mods: Mods, repeat: bool) -> Self {
        Self {
            key,
            physical,
            mods,
            repeat,
            occurrence: 0,
            chosen: None,
        }
    }
    pub fn same_keys(&self, other: &Self) -> bool {
        (self.key, self.physical, self.mods, self.repeat, self.chosen)
            == (
                other.key,
                other.physical,
                other.mods,
                other.repeat,
                other.chosen,
            )
    }
}

/// The contexts active now, which the editor says as it goes through the
/// frame: what a press can be left to, or conflict with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    contexts: Vec<Context>,
    /// The states the window is in, which some bindings don't run in.
    now: Guards,
}

impl Live {
    pub fn new(contexts: Vec<Context>) -> Self {
        Self {
            contexts,
            now: Guards::NONE,
        }
    }
    /// With the window in the states `now`.
    pub fn during(mut self, now: Guards) -> Self {
        self.now = now;
        self
    }
    pub fn has(&self, context: Context) -> bool {
        self.contexts.contains(&context)
    }
    /// Whether `binding`'s handler can take a press now: its context is
    /// active and none of its guards holds.
    pub fn runs(&self, binding: &Binding) -> bool {
        self.has(binding.context) && !binding.guards.meets(self.now)
    }
}

/// How a binding reads a press of a number-row key that types a symbol
/// (AZERTY's `'` on the 4 key): as the digit, or as the symbol.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    Digit,
    Symbol,
    /// Not a number-row key that types a symbol.
    Plain,
}

/// How the first of `chords` that `press` is reads it, if one is.
pub fn reading(chords: &[Default], press: &Press, variants: Mods) -> Option<Reading> {
    let default = chords.iter().find(|d| d.matches(press, variants))?;
    let symbol_on_digit_row =
        crate::app::shell::key_match::shortcut_key(press.key, press.physical) != press.key;
    Some(if !symbol_on_digit_row {
        Reading::Plain
    } else if default.read_key(press.key, press.physical) == press.key {
        Reading::Symbol
    } else {
        Reading::Digit
    })
}

/// Whether `key` is a modifier pressed as a key of its own.
pub fn is_modifier(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::SuperLeft
            | KeyCode::SuperRight
    )
}

/// The chord a captured press stands for, for a command whose chords
/// `template` stands for: its key as that command reads keys (the Basic
/// panel's by their place, the number row by its place where the command goes
/// by what keys type), with the modifiers held for it, except that on a
/// punctuation key Shift and Alt are left out, as a layout may need them to
/// type the symbol at all ([`Chord::free`]).
pub fn chord_of(press: &Press, template: Option<&Default>) -> Chord {
    let key = match template.map(|t| t.matching) {
        Some(KeyMatch::Place) => press.physical.unwrap_or(press.key),
        Some(KeyMatch::Logical) => press.key,
        Some(KeyMatch::Typed) | None => {
            crate::app::shell::key_match::shortcut_key(press.key, press.physical)
        }
    };
    let mut mods = press.mods;
    if chord::is_punctuation(key) {
        mods = mods.without(Mods::SHIFT.with(Mods::ALT));
    }
    Chord::new(key, mods)
}

/// The presses taken in one pass, and those reserved for a binding of higher
/// precedence (by its static address).
#[derive(Clone, std::default::Default)]
pub struct Taken {
    pub pass: u64,
    pub presses: Vec<Press>,
    pub reserved: Vec<(Press, usize)>,
    /// Preferences is waiting for a key to bind: no binding takes any.
    pub capturing: bool,
    /// The chords the macOS menu takes before the UI sees them.
    pub menu: Vec<Chord>,
}

/// A binding's identity: bindings are statics.
fn binding_address(binding: &Binding) -> usize {
    std::ptr::from_ref(binding) as usize
}

/// What becomes of a press a binding matches.
#[derive(Clone, Copy)]
pub enum Verdict<'b> {
    Run,
    /// Left to a binding of higher precedence, which may take it later.
    Leave,
    /// Two bindings of the highest precedence that can take it have it: neither
    /// runs, nor anything below them.
    Conflict(&'b Binding, &'b Binding),
}

/// Decides whether `binding`, which matches `press`, runs it under the user's
/// chords' precedence rules.
///
/// Among the bindings that can take `press` now (their context active in `live`
/// and none of their guards holding), the highest level owns it: a lower
/// binding leaves it and reserves it in `state` for that owner alone. Two
/// commands on that level that both match conflict: neither runs and the
/// caller reports both. On the number row, a binding of the digit comes before
/// one of the symbol the key types. Only where user-chosen chords are involved:
/// built-in defaults keep their explicit handler order.
pub fn arbitrate<'b>(
    map: &Effective,
    live: Option<&Live>,
    state: &mut Taken,
    press: &Press,
    binding: &'b Binding,
) -> Verdict<'b> {
    // Taken by a conflict earlier in a handler's walk of the presses.
    if state.presses.contains(press) {
        return Verdict::Leave;
    }
    if let Some((_, owner)) = state.reserved.iter().find(|(p, _)| p == press) {
        return if *owner == binding_address(binding) {
            Verdict::Run
        } else {
            Verdict::Leave
        };
    }
    if map.is_default() {
        return Verdict::Run;
    }
    let Some(live) = live else {
        return Verdict::Run;
    };
    let mine_chords = map.defaults_of(binding);
    let Some(mine) = reading(&mine_chords, press, binding.variants) else {
        return Verdict::Run;
    };
    let mut rivals: Vec<(&'static Binding, Reading)> = map
        .bindings()
        .filter(|other| {
            other.command != binding.command
                && live.runs(other)
                && other.context.overlaps(binding.context)
        })
        .filter_map(|other| {
            let chords = map.defaults_of(other);
            reading(&chords, press, other.variants).map(|r| (other, r))
        })
        .collect();
    let users = map.chosen(binding.command) || rivals.iter().any(|(o, _)| map.chosen(o.command));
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
            state.reserved.push((*press, binding_address(owner)));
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

/// Formats the user-facing conflict message when `a` and `b` share `press` at
/// the same precedence level.
pub fn conflict_report(
    map: &Effective,
    press: &Press,
    binding: &Binding,
    a: &Binding,
    b: &Binding,
) -> String {
    let chord = map
        .defaults_of(binding)
        .iter()
        .find(|d| d.matches(press, binding.variants))
        .map(Default::label)
        .unwrap_or_default();
    let title = |b: &Binding| map.command(b.command).map_or(b.command, |c| c.title);
    format!(
        "{chord} is the key of both \u{201c}{}\u{201d} and \u{201c}{}\u{201d}, so neither ran. \
         Change one in Preferences > Shortcuts.",
        title(a),
        title(b)
    )
}
