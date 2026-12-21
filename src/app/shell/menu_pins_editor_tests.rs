//! Pins of the menu bar's key map commands: each item runs its command as a
//! press of its key would, where its key runs.
use super::keymap_pins_harness::*;
use crate::app::shell::frame_keys::FrameKeys;
use crate::platform::menu::Action;
use eframe::egui;

const PLACES: [Place; 9] = [
    Place::Grid,
    Place::Loupe,
    Place::Compare,
    Place::Survey,
    Place::Develop,
    Place::Crop,
    Place::Remove,
    Place::Mask,
    Place::Guided,
];

/// `action` chosen in a new editor in `place`, and the frame after: the
/// commands no handler took, or `None` when the item is off there.
fn choose(place: Place, action: Action) -> Option<Vec<&'static str>> {
    let mut f = Fixture::new(place);
    let ctx = f.e.context.clone();
    if !f.e.menu_state(action, &ctx).0 {
        return None;
    }
    f.e.menu_action(action, &ctx);
    f.frame(Vec::new());
    Some(FrameKeys::of(&ctx).chosen_left())
}

#[test]
fn each_command_item_runs_where_it_is_on() {
    let mut failed = Vec::new();
    for action in crate::window_platform::menu::commands() {
        let mut on = false;
        for place in PLACES {
            if let Some(left) = choose(place, action) {
                on = true;
                if !left.is_empty() {
                    failed.push(format!("{action:?} in {place:?}: {left:?} left"));
                }
            }
        }
        if !on {
            failed.push(format!("{action:?} is off everywhere"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The editor's fingerprint after one frame in a new editor in `place`,
/// `before` it.
fn after(place: Place, before: impl FnOnce(&mut Fixture)) -> Vec<(&'static str, String)> {
    let mut f = Fixture::new(place);
    before(&mut f);
    f.fingerprint()
}

/// Outside a tool: an open tool's keys are its own (X turns the crop, [ and ]
/// size the brush, Delete takes a spot away), its menu items the photo's.
#[test]
fn each_command_item_does_what_its_key_does() {
    use crate::app::shell::frame_keys::key_to_egui;
    use crate::app::shell::keymap::{Effective, Mods};
    let map = Effective::default();
    let mut failed = Vec::new();
    let mut checked = 0;
    for action in crate::window_platform::menu::commands() {
        let Action::Command(id) = action else {
            unreachable!()
        };
        let chords: Vec<_> = map
            .bindings_of(id)
            .iter()
            .filter_map(|b| map.defaults_of(b).first().and_then(|d| d.chords().next()))
            .collect();
        for place in PLACES {
            if place_has_tool(place) || choose(place, action).is_none() {
                continue;
            }
            let chosen = after(place, |f| {
                let ctx = f.e.context.clone();
                f.e.menu_action(action, &ctx);
                f.frame(Vec::new());
            });
            let same = chords.is_empty()
                || chords.iter().any(|c| {
                    let m = modifiers([
                        c.mods.contains(Mods::CMD),
                        c.mods.contains(Mods::CTRL),
                        c.mods.contains(Mods::ALT),
                        c.mods.contains(Mods::SHIFT),
                    ]);
                    let key = key_to_egui(c.key);
                    after(place, |f| f.frame(tap_events(key, key, m))) == chosen
                });
            checked += 1;
            if !same {
                failed.push(format!("{id} in {place:?}"));
            }
        }
    }
    assert!(checked > 0);
    assert!(
        failed.is_empty(),
        "the item and its key differ:\n{}",
        failed.join("\n")
    );
}

fn place_has_tool(place: Place) -> bool {
    matches!(
        place,
        Place::Crop | Place::Remove | Place::Mask | Place::Guided
    )
}

/// `name`'s value in `fingerprint`.
fn field(fingerprint: &[(&'static str, String)], name: &str) -> String {
    fingerprint
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// `action` chosen in `f`'s editor, and one frame.
fn chosen_in(f: &mut Fixture, action: Action) {
    let ctx = f.e.context.clone();
    f.e.menu_actions(vec![action], &ctx);
    f.frame(Vec::new());
}

#[test]
fn with_the_crop_open_rejected_rejects_and_x_turns_the_crop() {
    let before = Fixture::new(Place::Crop).fingerprint();
    let chosen = after(Place::Crop, |f| chosen_in(f, Action::Command("reject")));
    assert!(field(&chosen, "photos").contains("3:r0f-1_"));
    assert_eq!(field(&chosen, "aspect"), field(&before, "aspect"));
    let x = egui::Key::X;
    let pressed = after(Place::Crop, |f| {
        f.frame(tap_events(x, x, egui::Modifiers::NONE))
    });
    assert_eq!(field(&pressed, "photos"), field(&before, "photos"));
    assert_ne!(field(&pressed, "aspect"), field(&before, "aspect"));
}

#[test]
fn with_a_tool_open_delete_photos_asks_about_the_photo() {
    for place in [Place::Crop, Place::Remove, Place::Mask, Place::Guided] {
        let before = Fixture::new(place).fingerprint();
        let chosen = after(place, |f| chosen_in(f, Action::Command("delete")));
        assert_ne!(
            field(&chosen, "dialog"),
            field(&before, "dialog"),
            "{place:?}"
        );
    }
}

#[test]
fn a_color_label_with_no_key_labels_the_selection() {
    let chosen = after(Place::Grid, |f| {
        chosen_in(f, Action::Command("label:green"))
    });
    let photos = field(&chosen, "photos");
    for i in 1..=3 {
        assert!(photos.contains(&format!("{i}:r0f0G")), "{photos}");
    }
}

#[test]
fn what_is_chosen_after_a_command_waits_for_its_frame() {
    let mut f = Fixture::new(Place::Grid);
    let ctx = f.e.context.clone();
    let before = field(&f.fingerprint(), "selected");
    f.e.menu_actions(vec![Action::Command("delete"), Action::SelectAll], &ctx);
    f.frame(Vec::new());
    // Delete Photos… asked about the selection as it was.
    let asked = f.fingerprint();
    // The harness shows "-" while no dialog is open.
    assert_ne!(field(&asked, "dialog"), "-");
    assert_eq!(field(&asked, "selected"), before);
}

#[test]
fn two_commands_chosen_before_a_frame_both_run() {
    let mut f = Fixture::new(Place::Develop);
    let ctx = f.e.context.clone();
    f.e.menu_actions(
        vec![
            Action::Command("rating:raise"),
            Action::Command("rating:raise"),
        ],
        &ctx,
    );
    // A frame whose first pass is discarded runs one of them still.
    f.discard_once = true;
    let passes = ctx.cumulative_pass_nr();
    f.frame(Vec::new());
    assert_eq!(ctx.cumulative_pass_nr(), passes + 2, "a second pass ran");
    assert!(field(&f.fingerprint(), "photos").contains("3:r1f0_"));
    f.frame(Vec::new());
    assert!(field(&f.fingerprint(), "photos").contains("3:r2f0_"));
}

#[test]
fn a_key_appkit_cant_show_stays_with_the_keys() {
    let f = Fixture::new(Place::Grid);
    let ctx = f.e.context.clone();
    assert!(f.e.menu_state(Action::Command("virtual_copy"), &ctx).0);
    let quote = crate::app::shell::keymap::Chord::parse("Cmd+'").expect("a chord");
    assert!(!f.e.menu_chords(&ctx, true).contains(&quote));
}

#[test]
fn enable_auto_sync_is_checked_while_it_is_on() {
    let mut f = Fixture::new(Place::Develop);
    let ctx = f.e.context.clone();
    let auto_sync = Action::Command("auto_sync");
    assert!(!f.e.menu_state(auto_sync, &ctx).1);
    f.e.core.session.auto_sync = true;
    assert!(f.e.menu_state(auto_sync, &ctx).1);
}

#[test]
fn a_view_item_is_checked_while_its_view_is_on() {
    let views = [
        "magnifier",
        "reference_view",
        "clipping",
        "compare",
        "camera_thumbnail",
        "before_after:left_right",
        "before_after:top_bottom",
        "before_after:split",
        "chrome",
    ];
    for id in views {
        let mut f = Fixture::new(Place::Develop);
        let ctx = f.e.context.clone();
        let checked = |f: &Fixture| {
            views
                .iter()
                .filter(|v| f.e.menu_state(Action::Command(v), &ctx).1)
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(checked(&f), [""; 0], "{id}");
        f.e.menu_actions(vec![Action::Command(id)], &ctx);
        f.frame(Vec::new());
        assert_eq!(checked(&f), [id]);
        f.e.menu_actions(vec![Action::Command(id)], &ctx);
        f.frame(Vec::new());
        assert_eq!(checked(&f), [""; 0], "{id} off");
    }
}

#[test]
fn the_toolbars_top_and_bottom_split_checks_no_item() {
    use crate::app::develop::before_after::{Axis, Compare};
    let mut f = Fixture::new(Place::Develop);
    let ctx = f.e.context.clone();
    let split = Action::Command("before_after:split");
    f.e.set_compare(Compare::Split(Axis::TopBottom));
    assert!(!f.e.menu_state(split, &ctx).1);
    // Choosing it shows its own split, checked, which it then turns off.
    f.e.menu_actions(vec![split], &ctx);
    f.frame(Vec::new());
    assert!(f.e.view.compare == Compare::Split(Axis::LeftRight));
    assert!(f.e.menu_state(split, &ctx).1);
}

#[test]
fn magnifier_is_unchecked_where_no_photos_show() {
    let mut f = Fixture::new(Place::Grid);
    let ctx = f.e.context.clone();
    let magnifier = Action::Command("magnifier");
    f.e.view.magnifier.on = true;
    assert!(f.e.menu_state(magnifier, &ctx).1);
    f.e.onboarding.visible = true;
    assert!(!f.e.menu_state(magnifier, &ctx).1);
    f.e.onboarding.visible = false;
    f.e.library_host().unwrap().open_people();
    assert!(!f.e.menu_state(magnifier, &ctx).1);
}

#[test]
fn show_clipping_is_unchecked_in_the_library() {
    let mut f = Fixture::new(Place::Develop);
    let ctx = f.e.context.clone();
    let clipping = Action::Command("clipping");
    f.e.menu_actions(vec![clipping], &ctx);
    f.frame(Vec::new());
    assert!(f.e.menu_state(clipping, &ctx).1);
    f.e.menu_actions(vec![Action::Library], &ctx);
    f.frame(Vec::new());
    assert!(!f.e.menu_state(clipping, &ctx).1);
}

#[test]
fn a_frame_that_runs_an_item_leaves_the_keys_pressed_with_it() {
    // Shift+Right would take the selection on to photo 4 before Group into
    // Stack, and Shift+5 would rate and move on before Delete Photos….
    let right = egui::Key::ArrowRight;
    let five = egui::Key::Num5;
    for (command, key) in [("stack:group", right), ("delete", five)] {
        let mut f = Fixture::new(Place::Grid);
        let before = f.fingerprint();
        let ctx = f.e.context.clone();
        f.e.menu_actions(vec![Action::Command(command)], &ctx);
        f.frame(tap_events(key, key, egui::Modifiers::SHIFT));
        let after = f.fingerprint();
        // Grouping leaves the stack's top selected.
        if command == "delete" {
            assert_eq!(field(&after, "selected"), field(&before, "selected"));
        }
        assert!(!field(&after, "photos").contains("r5"), "{command}");
        let photos = field(&after, "photos");
        assert!(!photos.contains("4:r0f0_s"), "{photos}");
    }
}

#[test]
fn with_a_tool_open_only_plain_delete_stays_with_the_tool() {
    // Delete Rejected Photos… shows Cmd+Delete in the menu, which AppKit runs
    // as the item: Cmd+Backspace asks the same, and plain Delete asks nothing.
    let mut asked = Vec::new();
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        for (m, name) in [
            (egui::Modifiers::COMMAND, "Cmd"),
            (egui::Modifiers::NONE, "plain"),
        ] {
            let before = Fixture::new(Place::Crop).fingerprint();
            let after = after(Place::Crop, |f| f.frame(tap_events(key, key, m)));
            if field(&after, "dialog") != field(&before, "dialog") {
                asked.push(format!("{name} {key:?}"));
            }
        }
    }
    assert_eq!(asked, ["Cmd Delete", "Cmd Backspace"]);
}
