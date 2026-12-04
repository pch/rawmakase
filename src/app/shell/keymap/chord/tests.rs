use super::*;

const CMD_SHIFT: Mods = Mods::CMD.with(Mods::SHIFT);

fn chord(text: &str) -> Chord {
    Chord::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[test]
fn a_chord_prints_as_it_reads() {
    for text in [
        "Cmd+Shift+E",
        "Cmd+Alt+Shift+Delete",
        "Shift+Esc",
        "Return",
        "Page Up",
        "Page Down",
        "Left",
        "Cmd+'",
        "Cmd+,",
        "Cmd+/",
        "Cmd+=",
        "Cmd+-",
        "Cmd++",
        "+",
        "`",
        "[",
        "{",
        "?",
        "\\",
        "Shift+\\",
        "|",
        "Cmd+0",
        "Cmd+Alt+0",
        "F2",
        "Shift+F8",
        "Tab",
    ] {
        assert_eq!(chord(text).to_string(), text);
    }
    assert_eq!(chord("Cmd+Shift+E"), Chord::new(Key::E, CMD_SHIFT));
    assert_eq!(chord("Cmd++"), Chord::new(Key::Plus, Mods::CMD));
    assert_eq!(chord("Shift++"), Chord::new(Key::Plus, Mods::SHIFT));
    assert_eq!(chord("Cmd+-"), Chord::new(Key::Minus, Mods::CMD));
}

#[test]
fn every_key_and_modifier_set_survives_printing() {
    let keys = [
        Key::A,
        Key::Z,
        Key::Num0,
        Key::Num9,
        Key::Escape,
        Key::Enter,
        Key::Tab,
        Key::Delete,
        Key::Backspace,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::ArrowLeft,
        Key::ArrowDown,
        Key::F2,
        Key::F8,
    ]
    .into_iter()
    .chain([
        Key::Comma,
        Key::Period,
        Key::Minus,
        Key::Equals,
        Key::Plus,
        Key::Slash,
        Key::Questionmark,
        Key::Backslash,
        Key::Pipe,
        Key::OpenBracket,
        Key::CloseBracket,
        Key::OpenCurlyBracket,
        Key::CloseCurlyBracket,
        Key::Backtick,
        Key::Quote,
        Key::Semicolon,
        Key::Colon,
        Key::Exclamationmark,
    ]);
    for key in keys {
        for bits in 0..16u8 {
            let mods = Mods(bits);
            // Off the Mac there is no Ctrl apart from Cmd to write.
            if mods.contains(Mods::CTRL) && !cfg!(target_os = "macos") {
                continue;
            }
            let c = Chord::new(key, mods);
            assert_eq!(Chord::parse(&c.to_string()), Ok(c), "{c}");
        }
    }
}

#[test]
fn modifiers_print_in_one_order_whatever_order_they_are_read_in() {
    assert_eq!(chord("Shift+Alt+Cmd+K").to_string(), "Cmd+Alt+Shift+K");
    assert_eq!(chord("shift+cmd+e").to_string(), "Cmd+Shift+E");
    assert_eq!(chord(" Cmd + Shift + E ").to_string(), "Cmd+Shift+E");
}

#[test]
fn platform_names_read_as_the_modifier_they_are() {
    assert_eq!(chord("Option+Y"), chord("Alt+Y"));
    assert_eq!(chord("Command+Z"), chord("Cmd+Z"));
    assert_eq!(chord("Control+Z"), chord("Ctrl+Z"));
    // Ctrl is a modifier of its own only on a Mac; elsewhere it is the command key.
    let ctrl_z = chord("Ctrl+Z");
    if cfg!(target_os = "macos") {
        assert_eq!(ctrl_z, Chord::new(Key::Z, Mods::CTRL));
        assert_eq!(ctrl_z.to_string(), "Ctrl+Z");
        assert_eq!(chord("Cmd+Ctrl+Z").to_string(), "Cmd+Ctrl+Z");
    } else {
        assert_eq!(ctrl_z, Chord::new(Key::Z, Mods::CMD));
        assert_eq!(ctrl_z.to_string(), "Cmd+Z");
        assert_eq!(
            Chord::parse("Cmd+Ctrl+Z"),
            Err(ChordError::Repeated("Ctrl".into()))
        );
    }
}

#[test]
fn text_that_is_no_chord_says_why() {
    assert_eq!(Chord::parse(""), Err(ChordError::NoKey));
    assert_eq!(Chord::parse("Cmd+"), Err(ChordError::NoKey));
    assert_eq!(
        Chord::parse("Hyper+R"),
        Err(ChordError::UnknownModifier("Hyper".into()))
    );
    assert_eq!(
        Chord::parse("Cmd+Banana"),
        Err(ChordError::UnknownKey("Banana".into()))
    );
    assert_eq!(
        Chord::parse("Shift+Shift+A"),
        Err(ChordError::Repeated("Shift".into()))
    );
}

#[test]
fn every_serialized_keymap_key_name_and_modifier_syntax_round_trips() {
    // Pin every single KeyCode's serialized key name in keymap.toml so
    // existing user keymap.toml files stay 100% compatible.
    let pinned: &[(Key, &str)] = &[
        (Key::ArrowDown, "Down"),
        (Key::ArrowLeft, "Left"),
        (Key::ArrowRight, "Right"),
        (Key::ArrowUp, "Up"),
        (Key::Escape, "Esc"),
        (Key::Tab, "Tab"),
        (Key::Backspace, "Backspace"),
        (Key::Enter, "Return"),
        (Key::Insert, "Insert"),
        (Key::Delete, "Delete"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::PageUp, "Page Up"),
        (Key::PageDown, "Page Down"),
        (Key::Copy, "Copy"),
        (Key::Cut, "Cut"),
        (Key::Paste, "Paste"),
        (Key::Space, "Space"),
        (Key::Colon, ":"),
        (Key::Comma, ","),
        (Key::Minus, "-"),
        (Key::Period, "."),
        (Key::Plus, "+"),
        (Key::Equals, "="),
        (Key::Semicolon, ";"),
        (Key::OpenBracket, "["),
        (Key::CloseBracket, "]"),
        (Key::OpenCurlyBracket, "{"),
        (Key::CloseCurlyBracket, "}"),
        (Key::Backtick, "`"),
        (Key::Backslash, "\\"),
        (Key::Slash, "/"),
        (Key::Pipe, "|"),
        (Key::Questionmark, "?"),
        (Key::Exclamationmark, "!"),
        (Key::Quote, "'"),
        (Key::Num0, "0"),
        (Key::Num1, "1"),
        (Key::Num2, "2"),
        (Key::Num3, "3"),
        (Key::Num4, "4"),
        (Key::Num5, "5"),
        (Key::Num6, "6"),
        (Key::Num7, "7"),
        (Key::Num8, "8"),
        (Key::Num9, "9"),
        (Key::A, "A"),
        (Key::B, "B"),
        (Key::C, "C"),
        (Key::D, "D"),
        (Key::E, "E"),
        (Key::F, "F"),
        (Key::G, "G"),
        (Key::H, "H"),
        (Key::I, "I"),
        (Key::J, "J"),
        (Key::K, "K"),
        (Key::L, "L"),
        (Key::M, "M"),
        (Key::N, "N"),
        (Key::O, "O"),
        (Key::P, "P"),
        (Key::Q, "Q"),
        (Key::R, "R"),
        (Key::S, "S"),
        (Key::T, "T"),
        (Key::U, "U"),
        (Key::V, "V"),
        (Key::W, "W"),
        (Key::X, "X"),
        (Key::Y, "Y"),
        (Key::Z, "Z"),
        (Key::F1, "F1"),
        (Key::F2, "F2"),
        (Key::F3, "F3"),
        (Key::F4, "F4"),
        (Key::F5, "F5"),
        (Key::F6, "F6"),
        (Key::F7, "F7"),
        (Key::F8, "F8"),
        (Key::F9, "F9"),
        (Key::F10, "F10"),
        (Key::F11, "F11"),
        (Key::F12, "F12"),
        (Key::F13, "F13"),
        (Key::F14, "F14"),
        (Key::F15, "F15"),
        (Key::F16, "F16"),
        (Key::F17, "F17"),
        (Key::F18, "F18"),
        (Key::F19, "F19"),
        (Key::F20, "F20"),
        (Key::F21, "F21"),
        (Key::F22, "F22"),
        (Key::F23, "F23"),
        (Key::F24, "F24"),
        (Key::F25, "F25"),
        (Key::F26, "F26"),
        (Key::F27, "F27"),
        (Key::F28, "F28"),
        (Key::F29, "F29"),
        (Key::F30, "F30"),
        (Key::F31, "F31"),
        (Key::F32, "F32"),
        (Key::F33, "F33"),
        (Key::F34, "F34"),
        (Key::F35, "F35"),
        (Key::BrowserBack, "BrowserBack"),
        (Key::ShiftLeft, "ShiftLeft"),
        (Key::ShiftRight, "ShiftRight"),
        (Key::ControlLeft, "ControlLeft"),
        (Key::ControlRight, "ControlRight"),
        (Key::AltLeft, "AltLeft"),
        (Key::AltRight, "AltRight"),
        (Key::SuperLeft, "SuperLeft"),
        (Key::SuperRight, "SuperRight"),
        (Key::IntlBackslash, "IntlBackslash"),
    ];
    assert_eq!(
        pinned.len(),
        Key::ALL.len(),
        "every KeyCode variant must have a pinned serialized keymap.toml name"
    );
    for &(key, expected) in pinned {
        let plain = Chord::new(key, Mods::NONE);
        assert_eq!(plain.to_string(), expected, "serialized name of {key:?}");
        assert_eq!(Chord::parse(expected), Ok(plain), "parse of {expected:?}");
        // Also round-trip with every valid modifier combination for this platform.
        for bits in 0..16u8 {
            let mods = Mods(bits);
            if mods.contains(Mods::CTRL) && !cfg!(target_os = "macos") {
                continue;
            }
            let c = Chord::new(key, mods);
            let text = c.to_string();
            assert_eq!(Chord::parse(&text), Ok(c), "round-trip {text:?}");
        }
    }
    // Pin accepted legacy/alternate key names and modifier aliases in hand-edited keymap.toml.
    for (alias, expected) in [
        ("Escape", Chord::new(Key::Escape, Mods::NONE)),
        ("Enter", Chord::new(Key::Enter, Mods::NONE)),
        ("PageUp", Chord::new(Key::PageUp, Mods::NONE)),
        ("PageDown", Chord::new(Key::PageDown, Mods::NONE)),
        ("ArrowUp", Chord::new(Key::ArrowUp, Mods::NONE)),
        ("ArrowDown", Chord::new(Key::ArrowDown, Mods::NONE)),
        ("ArrowLeft", Chord::new(Key::ArrowLeft, Mods::NONE)),
        ("ArrowRight", Chord::new(Key::ArrowRight, Mods::NONE)),
        ("Minus", Chord::new(Key::Minus, Mods::NONE)),
        ("Plus", Chord::new(Key::Plus, Mods::NONE)),
        ("Quote", Chord::new(Key::Quote, Mods::NONE)),
        ("Backslash", Chord::new(Key::Backslash, Mods::NONE)),
        ("Slash", Chord::new(Key::Slash, Mods::NONE)),
        ("Command+Shift+e", Chord::new(Key::E, CMD_SHIFT)),
        ("Option+Alt+Shift+a", Chord::new(Key::A, Mods::NONE)), // checked below as Repeated
    ] {
        if alias == "Option+Alt+Shift+a" {
            assert_eq!(Chord::parse(alias), Err(ChordError::Repeated("Alt".into())));
        } else {
            assert_eq!(Chord::parse(alias), Ok(expected), "alias {alias:?}");
        }
    }
}

#[test]
fn variants_are_free_and_never_part_of_the_match() {
    let j = Chord::new(Key::J, Mods::NONE);
    let free = j.free(Mods::SHIFT, Mods::NONE);
    assert_eq!(free, Mods::SHIFT);
    assert!(j.accepts(Key::J, Mods::NONE, free));
    assert!(j.accepts(Key::J, Mods::SHIFT, free));
    assert!(!j.accepts(Key::J, Mods::ALT, free));
    assert!(!j.accepts(Key::J, Mods::SHIFT.with(Mods::ALT), free));
    // A letter has no punctuation rule.
    assert_eq!(j.free(Mods::NONE, Mods::NONE), Mods::NONE);
    assert!(!j.accepts(Key::K, Mods::NONE, free));
}

#[test]
fn shift_and_alt_are_free_on_punctuation_unless_named_or_rejected() {
    let both = Mods::SHIFT.with(Mods::ALT);
    let slash = Chord::new(Key::Slash, Mods::CMD);
    assert_eq!(slash.free(Mods::NONE, Mods::NONE), both);
    for held in [Mods::NONE, Mods::SHIFT, Mods::ALT, both] {
        assert!(slash.accepts(Key::Slash, Mods::CMD.with(held), both));
    }
    assert!(!slash.accepts(Key::Slash, Mods::NONE, both));
    assert!(!slash.accepts(Key::Slash, Mods::CMD.with(Mods::CTRL), both));
    // A chord that names Shift needs it; Alt stays free.
    let thumbnail = Chord::new(Key::Backslash, Mods::SHIFT);
    let free = thumbnail.free(Mods::NONE, Mods::NONE);
    assert_eq!(free, Mods::ALT);
    assert!(thumbnail.accepts(Key::Backslash, Mods::SHIFT, free));
    assert!(thumbnail.accepts(Key::Backslash, both, free));
    assert!(!thumbnail.accepts(Key::Backslash, Mods::NONE, free));
    // A rejected modifier is matched.
    let comma = Chord::new(Key::Comma, Mods::NONE);
    let free = comma.free(Mods::NONE, Mods::SHIFT);
    assert_eq!(free, Mods::ALT);
    assert!(!comma.accepts(Key::Comma, Mods::SHIFT, free));
    assert!(comma.accepts(Key::Comma, Mods::ALT, free));
}
