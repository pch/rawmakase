//! Editor tests of the Basic panel: the whole editor driven through its frames.
use super::super::detail::editor_tests::{button, frame, on_rail};
use crate::app::testing::{community_editor, labelled};
use crate::app::worker::Overlay;
use crate::rendered::ClipSide;
use eframe::egui;

/// As in Lightroom, Exposure, Highlights or Whites held with Alt shows the
/// highlights' threshold view in place of the photo, and Shadows or Blacks the
/// shadows', while the slider stays held and Alt stays down. The slider still
/// moves; a plain drag, and other sliders, show the photo.
#[test]
fn a_tone_slider_held_with_alt_shows_its_threshold_view_while_held() {
    let ctx = egui::Context::default();
    let mut e = community_editor(&ctx, "X-T20", false);
    let alt = egui::Modifiers::ALT;
    let none = egui::Modifiers::NONE;
    let tree = frame(&ctx, &mut e, none, vec![]);
    let rail = |label| on_rail(labelled(&tree, label).unwrap_or_else(|| panic!("{label}")));
    let highlights = Overlay::Threshold(ClipSide::Highlights, None);
    let shadows = Overlay::Threshold(ClipSide::Shadows, None);
    for (label, view) in [
        ("Exposure", highlights),
        ("Highlights", highlights),
        ("Whites", highlights),
        ("Shadows", shadows),
        ("Blacks", shadows),
    ] {
        let at = rail(label);
        frame(&ctx, &mut e, alt, button(at, true, alt));
        assert_eq!(e.overlay(), view, "{label}");
        frame(
            &ctx,
            &mut e,
            alt,
            vec![egui::Event::PointerMoved(at + egui::vec2(15., 0.))],
        );
        assert_eq!(e.overlay(), view, "{label}, dragged");
        frame(
            &ctx,
            &mut e,
            alt,
            button(at + egui::vec2(15., 0.), false, alt),
        );
        assert_eq!(e.overlay(), Overlay::None, "{label}, let go");
    }
    let r = e.document.edit.recipe();
    assert!(r.exposure != 0. && r.blacks != 0., "the sliders moved");

    // A command between frames (a MIDI dial, a script's save) draws no slider
    // and keeps it; Alt let go mid-drag shows the photo again.
    let whites = rail("Whites");
    frame(&ctx, &mut e, alt, button(whites, true, alt));
    crate::app::testing::in_edit_frame(&ctx, &mut e, |e| {
        e.document.edit.recipe_mut().contrast = 0.2;
    });
    assert_eq!(e.overlay(), highlights);
    frame(&ctx, &mut e, none, vec![]);
    assert_eq!(e.overlay(), Overlay::None);
    frame(&ctx, &mut e, none, button(whites, false, none));

    for label in ["Exposure", "Contrast", "Vibrance"] {
        let (at, modifiers) = match label {
            "Exposure" => (rail(label), none),
            _ => (rail(label), alt),
        };
        frame(&ctx, &mut e, modifiers, button(at, true, modifiers));
        assert_eq!(e.overlay(), Overlay::None, "{label}");
        frame(&ctx, &mut e, modifiers, button(at, false, modifiers));
    }
}

/// Before alone shows the photo's defaults and its sliders are disabled: a slider
/// already held when Before was turned on shows no threshold view when Alt is
/// pressed, which would replace Before's photo with the view. The whole window is
/// drawn, as it disables the panels.
#[test]
fn a_disabled_slider_held_with_alt_shows_no_threshold_view() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.module = crate::app::Module::Develop;
    e.onboarding.visible = false;
    let window = |e: &mut crate::app::Editor, modifiers, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 4000.),
                )),
                events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                    .chain(events)
                    .collect(),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let (alt, none) = (egui::Modifiers::ALT, egui::Modifiers::NONE);
    window(&mut e, none, vec![]);
    let tree = window(&mut e, none, vec![]);
    let exposure = on_rail(labelled(&tree, "Exposure").expect("Exposure"));
    window(&mut e, alt, button(exposure, true, alt));
    assert_eq!(
        e.overlay(),
        Overlay::Threshold(ClipSide::Highlights, None),
        "the edit"
    );
    window(&mut e, none, vec![]);
    e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
    window(&mut e, alt, vec![]);
    window(&mut e, alt, vec![]);
    assert_eq!(e.overlay(), Overlay::None, "Before alone");
    window(&mut e, none, button(exposure, false, none));
}

/// A slider's tooltip names its Alt view while the pointer rests on it, and hides
/// while the slider is held, so it never covers the values below as they change.
#[test]
fn a_held_slider_shows_no_tooltip() {
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|s| {
        s.interaction.tooltip_delay = 0.;
        s.interaction.show_tooltips_only_when_still = false;
    });
    let mut e = community_editor(&ctx, "X-T20", false);
    let none = egui::Modifiers::NONE;
    let tree = frame(&ctx, &mut e, none, vec![]);
    let whites = on_rail(labelled(&tree, "Whites").expect("Whites"));
    let tip = |tree: &egui::accesskit::TreeUpdate| {
        tree.nodes.iter().any(|(_, n)| {
            n.value()
                .or(n.label())
                .is_some_and(|t| t.contains("-drag to show clipping alone"))
        })
    };
    frame(&ctx, &mut e, none, vec![egui::Event::PointerMoved(whites)]);
    let hovered = frame(&ctx, &mut e, none, vec![]);
    assert!(tip(&hovered), "hovered: the tooltip names the view");
    frame(&ctx, &mut e, none, button(whites, true, none));
    let held = frame(
        &ctx,
        &mut e,
        none,
        vec![egui::Event::PointerMoved(whites + egui::vec2(10., 0.))],
    );
    assert!(!tip(&held), "held: no tooltip");
    frame(
        &ctx,
        &mut e,
        none,
        button(whites + egui::vec2(10., 0.), false, none),
    );
}
