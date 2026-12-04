//! Pure key-matching unit tests for `keymap` (independent of any GUI framework).
use super::{Binding, Context, Default, KeyCode as Key, Mods, Press};

fn typed(key: Key, physical: Key, mods: Mods) -> Press {
    Press::new(key, Some(physical), mods, false)
}

static F: Binding = Binding::new(
    "chrome",
    Context::Everywhere,
    &[Default::new(&[Key::F], Mods::NONE).once_per_press()],
);
static ANY_F: Binding = Binding::new(
    "chrome",
    Context::Everywhere,
    &[Default::new(&[Key::F], Mods::NONE)],
);
static RATE_UP: Binding = Binding::new(
    "rating:raise",
    Context::Everywhere,
    &[Default::new(&[Key::CloseBracket, Key::CloseCurlyBracket], Mods::NONE).rejecting(Mods::ALT)],
)
.variant(Mods::SHIFT);
static CLIPPING: Binding = Binding::new(
    "clipping",
    Context::Develop,
    &[Default::new(&[Key::J], Mods::NONE)],
);
static SHORTCUTS: Binding = Binding::new(
    "shortcuts",
    Context::Everywhere,
    &[Default::new(&[Key::Slash], Mods::CMD)],
);
static BEFORE: Binding = Binding::new(
    "compare",
    Context::Develop,
    &[Default::new(&[Key::Backslash], Mods::NONE).rejecting(Mods::SHIFT)],
);
static THUMBNAIL: Binding = Binding::new(
    "camera_thumbnail",
    Context::Develop,
    &[
        Default::new(&[Key::Pipe], Mods::NONE),
        Default::new(&[Key::Backslash], Mods::SHIFT),
    ],
);
static NEXT_SLIDER: Binding = Binding::new(
    "basic:next",
    Context::Develop,
    &[Default::new(&[Key::Period], Mods::NONE)
        .placed()
        .rejecting(Mods::ALT.with(Mods::SHIFT))],
);
static STEP_UP: Binding = Binding::new(
    "basic:increase",
    Context::Develop,
    &[Default::new(&[Key::Equals, Key::Plus], Mods::NONE).placed()],
)
.variant(Mods::ALT.with(Mods::SHIFT));

#[test]
fn chords_match_by_key_place_or_what_the_key_types() {
    // AZERTY's 4 key types `'`; Dvorak's `=` key types `]`.
    let quote = Press::new(Key::Quote, Some(Key::Num4), Mods::NONE, false);
    let bracket = Press::new(Key::CloseBracket, Some(Key::Equals), Mods::NONE, false);
    let none = Mods::NONE;
    let typed = Default::new(&[Key::Num4], none).typed();
    let logical = Default::new(&[Key::Quote], none);
    let placed = Default::new(&[Key::Equals], none).placed();
    assert!(typed.matches(&quote, none));
    assert!(logical.matches(&quote, none));
    assert!(placed.matches(&bracket, none));
    assert!(!Default::new(&[Key::Equals], none).matches(&bracket, none));
    assert!(
        Default::new(&[Key::CloseBracket], none)
            .typed()
            .matches(&bracket, none)
    );
    // Repeats only where the chord takes them.
    let held = Press::new(Key::F, Some(Key::F), Mods::NONE, true);
    assert!(ANY_F.matches(&held));
    assert!(!F.matches(&held));
}

#[test]
fn modifiers_match_exactly_on_a_letter() {
    let (shift, alt) = (Mods::SHIFT, Mods::ALT);
    assert!(CLIPPING.matches(&typed(Key::J, Key::J, Mods::NONE)));
    for extra in [shift, alt, Mods::CMD, Mods::CTRL, shift | alt] {
        assert!(
            !CLIPPING.matches(&typed(Key::J, Key::J, extra)),
            "J with {extra:?}"
        );
    }
}

#[test]
fn variants_are_passed_on_not_matched() {
    // Shift goes on to the next photo; Alt is not a variant and refused.
    assert!(RATE_UP.matches(&typed(Key::CloseBracket, Key::CloseBracket, Mods::NONE)));
    assert!(RATE_UP.matches(&typed(
        Key::CloseCurlyBracket,
        Key::CloseBracket,
        Mods::SHIFT
    )));
    assert!(!RATE_UP.matches(&typed(Key::CloseBracket, Key::CloseBracket, Mods::ALT)));
    assert!(!RATE_UP.matches(&typed(Key::CloseBracket, Key::CloseBracket, Mods::CMD)));
    // Shift and Alt pick the step; Cmd is another key.
    for m in [Mods::NONE, Mods::SHIFT, Mods::ALT, Mods::SHIFT | Mods::ALT] {
        assert!(
            STEP_UP.matches(&typed(Key::Equals, Key::Equals, m)),
            "= with {m:?}"
        );
    }
    assert!(!STEP_UP.matches(&typed(Key::Equals, Key::Equals, Mods::CMD)));
}

#[test]
fn shift_and_alt_on_punctuation_are_free_unless_named_or_rejected() {
    let cmd = Mods::CMD;
    let (shift, alt) = (Mods::SHIFT, Mods::ALT);
    // German Cmd+/ is Cmd+Shift+7; a Mac types other symbols with Option.
    assert!(SHORTCUTS.matches(&typed(Key::Slash, Key::Num7, cmd | shift)));
    assert!(SHORTCUTS.matches(&typed(Key::Slash, Key::Slash, cmd | alt)));
    assert!(!SHORTCUTS.matches(&typed(Key::Slash, Key::Slash, Mods::NONE)));
    // Ctrl is never free: on a Mac Cmd+Ctrl+/ is another chord.
    assert!(!SHORTCUTS.matches(&typed(Key::Slash, Key::Slash, Mods::CTRL)));
    // `\` rejects Shift, which Shift+`\` names.
    assert!(BEFORE.matches(&typed(Key::Backslash, Key::Backslash, Mods::NONE)));
    assert!(BEFORE.matches(&typed(Key::Backslash, Key::Backslash, alt)));
    assert!(!BEFORE.matches(&typed(Key::Backslash, Key::Backslash, shift)));
    assert!(!BEFORE.matches(&typed(Key::Backslash, Key::Backslash, cmd)));
    assert!(THUMBNAIL.matches(&typed(Key::Backslash, Key::Backslash, shift)));
    // German macOS: Option+7 types |, Option+Shift+7 types \.
    assert!(THUMBNAIL.matches(&typed(Key::Pipe, Key::Num7, alt)));
    assert!(THUMBNAIL.matches(&typed(Key::Backslash, Key::Num7, alt | shift)));
    assert!(!THUMBNAIL.matches(&typed(Key::Backslash, Key::Backslash, alt)));
    assert!(!THUMBNAIL.matches(&typed(Key::Pipe, Key::Backslash, cmd | shift)));
    // The Basic panel's `.` refuses Shift and Alt.
    assert!(NEXT_SLIDER.matches(&typed(Key::Period, Key::Period, Mods::NONE)));
    assert!(!NEXT_SLIDER.matches(&typed(Key::Period, Key::Period, shift)));
    assert!(!NEXT_SLIDER.matches(&typed(Key::Period, Key::Period, alt)));
}
