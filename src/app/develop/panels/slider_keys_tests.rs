//! Slider Keys in the app, driven by key and wheel events and frames as a person
//! would: what a held letter moves, what History records, and what the mode takes.
use super::*;
use crate::app::Module;
use crate::camera_data::{CameraImage, Metadata};
use eframe::egui::{Modifiers, Pos2, Rect, Vec2};
use std::sync::Arc;

fn develop() -> Editor {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let metadata = Metadata {
        width: 8,
        height: 8,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    e.core.document.metadata = Some(metadata.clone());
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 8,
        height: 8,
        pixels: vec![[0.1; 3]; 64].into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    e
}

/// The text drawn in a frame, with its color and where it landed.
type Texts = Vec<(String, egui::Color32, Rect)>;

/// Runs a frame with `events` and returns the text it drew.
fn frame(e: &mut Editor, events: Vec<egui::Event>) -> Texts {
    let ctx = e.context.clone();
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(2400., 900.))),
        events,
        ..Default::default()
    };
    // As eframe's `raw_input_hook`, where Slider Keys reads the keys.
    e.slider_key_input(&ctx, &mut input);
    let mut output = ctx.run_ui(input, |ui| e.draw(ui));
    output.textures_delta.clear();
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.galley.job.sections.first()?.format.color,
                t.visual_bounding_rect(),
            )),
            _ => None,
        })
        .collect()
}

/// Whether a slider label `name` is drawn lit, as the keys' slider is.
fn lit(e: &Editor, texts: &Texts, name: &str) -> bool {
    let bright =
        crate::app::ui::theme::palette(&e.context).tone(crate::app::ui::design::Tone::BRIGHT);
    texts
        .iter()
        .any(|(t, color, _)| t == name && *color == bright)
}

fn drawn(texts: &Texts, name: &str) -> bool {
    texts.iter().any(|(t, ..)| t == name)
}

fn key(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers,
    }
}

fn press(k: Key, modifiers: Modifiers) -> egui::Event {
    key(k, true, false, modifiers)
}

fn release(k: Key) -> egui::Event {
    key(k, false, false, Modifiers::NONE)
}

fn wheel(lines: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0., lines),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    }
}

fn steps(e: &Editor) -> Vec<(String, String)> {
    let (steps, applied) = e.core.document.edit.history().steps();
    steps[..applied]
        .iter()
        .map(|s| (s.name.clone(), s.value.clone()))
        .collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn a_held_letter_moves_its_slider_as_one_history_step() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    assert!(steps(&e).is_empty(), "the letter alone is no edit");
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![key(Key::ArrowUp, true, true, Modifiers::SHIFT)],
    );
    frame(&mut e, vec![press(Key::ArrowLeft, Modifiers::ALT)]);
    frame(&mut e, vec![wheel(2.)]);
    // 0.1 + 0.33 - 0.02 + 2 × 0.1
    assert!(close(e.core.document.edit.recipe().exposure, 0.61));
    assert_eq!(e.view.slider_keys.moved(), Some(ParameterId::Exposure));
    assert!(steps(&e).is_empty(), "still held");
    frame(&mut e, vec![release(Key::E)]);
    assert_eq!(steps(&e), [("Exposure".to_string(), "+0.61".to_string())]);
    e.undo();
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
}

#[test]
fn the_mode_takes_its_letters_and_leaves_the_rest_when_off() {
    let mut e = develop();
    // Off: W is the White Balance tool, and arrows without a letter step nothing.
    frame(
        &mut e,
        vec![press(Key::W, Modifiers::NONE), release(Key::W)],
    );
    assert!(e.view.is(Tool::WhiteBalance));
    e.view.set_tool(Tool::None);
    e.view.slider_keys.on = true;
    frame(
        &mut e,
        vec![press(Key::W, Modifiers::NONE), release(Key::W)],
    );
    assert!(
        !e.view.is(Tool::WhiteBalance),
        "the mode's letter runs nothing"
    );
    let before = e.core.document.edit.recipe().clone();
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert_eq!(*e.core.document.edit.recipe(), before);
    // Cmd with a letter is never the mode's.
    frame(
        &mut e,
        vec![
            press(Key::E, Modifiers::COMMAND),
            press(Key::ArrowUp, Modifiers::COMMAND),
        ],
    );
    assert_eq!(*e.core.document.edit.recipe(), before);
}

#[test]
fn in_masking_the_selected_masks_slider_moves() {
    let mut e = develop();
    e.core
        .document
        .edit
        .change(None, |r| r.masks.push(Default::default()));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::C, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::C)]);
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.masks[0].adjust.contrast, 0.05));
    assert!(close(recipe.contrast, 0.));
    assert_eq!(
        steps(&e).last(),
        Some(&("Mask Contrast".to_string(), "+5".to_string()))
    );
    // A mask the user named goes by its name, over the photo and in History.
    e.core
        .document
        .edit
        .change(None, |r| r.masks[0].name = "Sky".into());
    frame(&mut e, vec![press(Key::C, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert!(drawn(&texts, "Sky Contrast  +10"), "{texts:?}");
    frame(&mut e, vec![release(Key::C)]);
    assert_eq!(
        steps(&e).last(),
        Some(&("Sky Contrast".to_string(), "+10".to_string()))
    );
}

#[test]
fn a_letter_with_a_modifier_runs_its_command_while_the_mode_is_on() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(
        &mut e,
        vec![press(Key::W, Modifiers::SHIFT), release(Key::W)],
    );
    assert!(e.view.is(Tool::Mask), "Shift+W opens Masking");
    e.view.set_tool(Tool::None);
    frame(
        &mut e,
        vec![press(Key::T, Modifiers::SHIFT), release(Key::T)],
    );
    assert!(e.view.is(Tool::Guided), "Shift+T opens Guided Upright");
    e.view.set_tool(Tool::None);
    // Shift pressed while W is held: W's repeats stay the mode's, and Shift
    // makes the arrows' steps large.
    frame(&mut e, vec![press(Key::W, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![
            key(Key::W, true, true, Modifiers::SHIFT),
            press(Key::ArrowUp, Modifiers::SHIFT),
        ],
    );
    assert!(!e.view.is(Tool::Mask), "a held W's repeat opens nothing");
    frame(&mut e, vec![release(Key::W)]);
    assert_eq!(
        steps(&e).last(),
        Some(&("Whites".to_string(), "+20".to_string()))
    );
}

#[test]
fn a_letter_alone_changes_nothing_and_the_slider_is_lit_only_while_it_moves() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    let before = e.core.document.edit.recipe().clone();
    frame(&mut e, vec![press(Key::C, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![]);
    assert!(drawn(&texts, "Contrast"), "the Basic panel is drawn");
    assert!(
        !lit(&e, &texts, "Contrast"),
        "the letter alone lights nothing"
    );
    frame(&mut e, vec![release(Key::C)]);
    assert_eq!(*e.core.document.edit.recipe(), before);
    assert_eq!(e.view.selected_setting, None);
    assert!(steps(&e).is_empty());
    // An arrow with the letter held lights the slider until the letter is let go.
    frame(&mut e, vec![press(Key::C, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![]);
    assert!(lit(&e, &texts, "Contrast"));
    assert!(drawn(&texts, "Contrast  +5"), "the label over the photo");
    frame(&mut e, vec![release(Key::C)]);
    let texts = frame(&mut e, vec![]);
    assert!(!lit(&e, &texts, "Contrast"));
    assert_eq!(e.view.selected_setting, None);
}

#[test]
fn in_masking_the_moving_masks_slider_is_lit() {
    let mut e = develop();
    e.core
        .document
        .edit
        .change(None, |r| r.masks.push(Default::default()));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::H, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowDown, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![]);
    assert!(
        lit(&e, &texts, "Highlights"),
        "the mask's Highlights slider"
    );
    assert!(!lit(&e, &texts, "Shadows"));
    frame(&mut e, vec![release(Key::H)]);
    let texts = frame(&mut e, vec![]);
    assert!(drawn(&texts, "Highlights"));
    assert!(!lit(&e, &texts, "Highlights"));
}

#[test]
fn the_letters_go_by_their_place() {
    let placed = |k: Key, place: Key, pressed: bool| egui::Event::Key {
        key: k,
        physical_key: Some(place),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut e = develop();
    e.view.slider_keys.on = true;
    // Dvorak types E on D's place: Dehaze moves, not Exposure.
    frame(&mut e, vec![placed(Key::E, Key::D, true)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![placed(Key::E, Key::D, false)]);
    let recipe = e.core.document.edit.recipe();
    assert!(recipe.effects.dehaze > 0.);
    assert!(close(recipe.exposure, 0.));
    // AZERTY types Q on A's place: Saturation moves, and Q opens no tool.
    frame(&mut e, vec![placed(Key::Q, Key::A, true)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![placed(Key::Q, Key::A, false)]);
    assert!(e.core.document.edit.recipe().saturation > 0.);
    assert!(!e.view.is(Tool::Remove));
    assert_eq!(steps(&e).len(), 2);
}

#[test]
fn a_trackpad_steps_once_per_twelve_points_and_forgets_the_rest_on_release() {
    let points = |p: f32| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0., p),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    };
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![points(7.)]);
    assert!(
        close(e.core.document.edit.recipe().exposure, 0.),
        "short of a step"
    );
    frame(&mut e, vec![points(7.)]);
    assert!(
        close(e.core.document.edit.recipe().exposure, 0.1),
        "14 points, one step"
    );
    frame(&mut e, vec![points(-30.)]);
    // 2 left over, less 30: two steps down, 4 short of a third.
    assert!(close(e.core.document.edit.recipe().exposure, -0.1));
    frame(&mut e, vec![release(Key::E)]);
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![points(-8.)]);
    assert!(
        close(e.core.document.edit.recipe().exposure, -0.1),
        "the rest is gone"
    );
    frame(&mut e, vec![release(Key::E)]);
}

#[test]
fn in_crop_x_and_a_are_the_crops_and_the_other_letters_the_modes() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    e.core.document.edit.setup_mut().crop = [0.1, 0.2, 0.5, 0.6];
    e.view.toggle(Tool::Crop);
    frame(&mut e, vec![]);
    let aspect = e.view.chosen_aspect;
    let crop = e.core.document.edit.recipe().crop;
    frame(
        &mut e,
        vec![press(Key::A, Modifiers::NONE), release(Key::A)],
    );
    assert_ne!(e.view.chosen_aspect, aspect, "A locks the aspect");
    frame(
        &mut e,
        vec![press(Key::X, Modifiers::NONE), release(Key::X)],
    );
    assert_ne!(
        e.core.document.edit.recipe().crop,
        crop,
        "X swaps the orientation"
    );
    let (texture, saturation) = {
        let r = e.core.document.edit.recipe();
        (r.effects.texture, r.saturation)
    };
    frame(&mut e, vec![press(Key::X, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::X)]);
    assert_eq!(e.core.document.edit.recipe().effects.texture, texture);
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    assert_eq!(e.core.document.edit.recipe().saturation, saturation);
    assert!(e.view.is(Tool::Crop));
}

#[test]
fn another_mask_or_leaving_masking_mid_hold_is_a_step_of_its_own() {
    let mut e = develop();
    e.core.document.edit.change(None, |r| {
        r.masks.push(Default::default());
        r.masks.push(Default::default());
    });
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    e.select_mask(Some(1), None);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    e.view.set_tool(Tool::None);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    let names: Vec<String> = steps(&e).into_iter().map(|s| s.0).collect();
    assert_eq!(
        names[names.len() - 3..],
        ["Mask Exposure", "Mask 2 Exposure", "Exposure"]
    );
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.masks[0].adjust.exposure, 0.1));
    assert!(close(recipe.masks[1].adjust.exposure, 0.1));
    assert!(close(recipe.exposure, 0.1));
}

#[test]
fn a_release_by_its_place_lets_go_though_it_types_another_letter() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    // Option changed what the place types: egui keeps the E it saw down.
    frame(
        &mut e,
        vec![egui::Event::Key {
            key: Key::Q,
            physical_key: Some(Key::E),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::ALT,
        }],
    );
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    assert_eq!(e.view.slider_keys.moved(), None, "nothing lit");
    assert_eq!(steps(&e).len(), 1);
    // Pressed again, which egui calls a repeat: it takes the letter up again.
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.2));
}

#[test]
fn a_frames_keys_count_in_the_order_they_came() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(
        &mut e,
        vec![
            press(Key::E, Modifiers::NONE),
            press(Key::ArrowUp, Modifiers::NONE),
            press(Key::C, Modifiers::NONE),
            press(Key::ArrowUp, Modifiers::NONE),
        ],
    );
    frame(&mut e, vec![]);
    frame(&mut e, vec![release(Key::E), release(Key::C)]);
    frame(&mut e, vec![]);
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.exposure, 0.1));
    assert!(close(recipe.contrast, 0.05));
    assert_eq!(
        steps(&e),
        [
            ("Exposure".to_string(), "+0.10".to_string()),
            ("Contrast".to_string(), "+5".to_string())
        ]
    );
    // An arrow before the letter's release in the same frame is still its step.
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![press(Key::ArrowUp, Modifiers::NONE), release(Key::E)],
    );
    assert!(close(e.core.document.edit.recipe().exposure, 0.2));
}

#[test]
fn a_pointer_press_ends_the_step_under_way() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    let at = Pos2::new(5., 5.);
    frame(
        &mut e,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert_eq!(steps(&e).len(), 1, "a drag starting now is not part of it");
    frame(
        &mut e,
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    assert_eq!(steps(&e).len(), 2);
}

#[test]
fn a_commands_repeat_without_its_modifier_takes_up_no_letter() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::W, Modifiers::SHIFT)]);
    frame(&mut e, vec![key(Key::W, true, true, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::W)]);
    assert!(close(e.core.document.edit.recipe().whites, 0.));
}

#[test]
fn a_wheel_notch_steps_by_its_own_modifiers() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., 1.),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::SHIFT,
        }],
    );
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.33));
}

#[test]
fn moving_a_masks_slider_hides_its_overlay_only_while_held() {
    let mut e = develop();
    e.core
        .document
        .edit
        .change(None, |r| r.masks.push(Default::default()));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.masking.overlay_choice = Some(true);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::S, Modifiers::NONE)]);
    assert!(
        matches!(
            e.overlay(),
            crate::app::worker::Overlay::Mask { index: 0, .. }
        ),
        "the letter alone keeps the overlay"
    );
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert_eq!(
        e.overlay(),
        crate::app::worker::Overlay::None,
        "hidden while moving the slider"
    );
    assert!(e.mask_overlay_on(), "user overlay toggle stays on");
    frame(&mut e, vec![release(Key::S)]);
    assert!(
        matches!(
            e.overlay(),
            crate::app::worker::Overlay::Mask { index: 0, .. }
        ),
        "returns once the key is released"
    );
    // A quick step (ArrowUp + release in the same frame) must not leave the
    // overlay hidden after the key is already up.
    frame(&mut e, vec![press(Key::S, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![press(Key::ArrowUp, Modifiers::NONE), release(Key::S)],
    );
    assert!(
        matches!(
            e.overlay(),
            crate::app::worker::Overlay::Mask { index: 0, .. }
        ),
        "quick step with same-frame release keeps overlay visible"
    );
    // With the overlay toggled off, it stays off after releasing the key.
    e.view.masking.overlay_choice = Some(false);
    frame(&mut e, vec![press(Key::S, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert_eq!(e.overlay(), crate::app::worker::Overlay::None);
    frame(&mut e, vec![release(Key::S)]);
    assert_eq!(e.overlay(), crate::app::worker::Overlay::None);
}

#[test]
fn a_step_for_a_mask_left_in_its_frame_moves_nothing() {
    let mut e = develop();
    e.core
        .document
        .edit
        .change(None, |r| r.masks.push(Default::default()));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    // Up, then Shift+W closing Masking, in one frame.
    frame(
        &mut e,
        vec![
            press(Key::ArrowUp, Modifiers::NONE),
            press(Key::W, Modifiers::SHIFT),
        ],
    );
    frame(&mut e, vec![]);
    frame(&mut e, vec![release(Key::E)]);
    assert!(!e.view.is(Tool::Mask));
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.exposure, 0.), "not the photo's");
    assert!(close(recipe.masks[0].adjust.exposure, 0.));
}

#[test]
fn an_undo_in_the_frame_of_a_step_keeps_history_and_settings_in_step() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![
            press(Key::ArrowUp, Modifiers::NONE),
            press(Key::Z, Modifiers::COMMAND),
        ],
    );
    frame(&mut e, vec![]);
    frame(&mut e, vec![release(Key::E)]);
    // Undone to 0, then a step of its own.
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    assert_eq!(steps(&e), [("Exposure".to_string(), "+0.10".to_string())]);
    e.undo();
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
}

#[test]
fn a_tools_key_while_a_letter_is_held_is_a_step_of_its_own() {
    let mut e = develop();
    e.core.document.edit.setup_mut().crop = [0.1, 0.2, 0.5, 0.6];
    e.view.toggle(Tool::Crop);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![]);
    let base = steps(&e).len();
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![press(Key::X, Modifiers::NONE), release(Key::X)],
    );
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    let names: Vec<String> = steps(&e).into_iter().map(|s| s.0).skip(base).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert_eq!(names[0], "Exposure");
    assert_ne!(names[1], "Exposure");
    assert_eq!(names[2], "Exposure");
}

#[test]
fn the_wheel_is_taken_only_while_a_letter_is_held_and_not_with_cmd() {
    let wheels = |e: &Editor| {
        e.context.input(|i| {
            i.events
                .iter()
                .filter(|e| matches!(e, egui::Event::MouseWheel { .. }))
                .count()
        })
    };
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    // egui never sees a notch taken: none of it scrolls in the frames after,
    // the letter let go.
    frame(&mut e, vec![wheel(1.), release(Key::E)]);
    assert_eq!(wheels(&e), 0);
    for _ in 0..3 {
        frame(&mut e, Vec::new());
        assert_eq!(e.context.input(|i| i.smooth_scroll_delta), Vec2::ZERO);
    }
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![wheel(1.), release(Key::E), wheel(1.)]);
    assert_eq!(wheels(&e), 1, "the notch after the release is the view's");
    assert!(close(e.core.document.edit.recipe().exposure, 0.2));
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., 1.),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::COMMAND,
        }],
    );
    assert_eq!(wheels(&e), 1, "Cmd with the wheel is the view's");
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.2));
}

#[test]
fn each_hold_of_a_letter_is_its_own_step_though_in_one_frame() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![
            press(Key::ArrowUp, Modifiers::NONE),
            release(Key::E),
            press(Key::E, Modifiers::NONE),
            press(Key::ArrowUp, Modifiers::NONE),
        ],
    );
    frame(&mut e, vec![]);
    frame(&mut e, vec![release(Key::E)]);
    assert_eq!(
        steps(&e),
        [
            ("Exposure".to_string(), "+0.10".to_string()),
            ("Exposure".to_string(), "+0.20".to_string())
        ]
    );
}

#[test]
fn a_masks_steps_stop_at_its_ends_one_by_one() {
    let mut e = develop();
    e.core.document.edit.change(None, |r| {
        r.masks.push(Default::default());
        r.masks[0].adjust.exposure = 4.;
    });
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![
            press(Key::ArrowUp, Modifiers::NONE),
            press(Key::ArrowDown, Modifiers::NONE),
        ],
    );
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(
        e.core.document.edit.recipe().masks[0].adjust.exposure,
        3.9
    ));
}

/// `e` with its key map in `dir`, where `set` changes it as Preferences does.
fn with_keymap(e: &mut Editor, dir: &tempfile::TempDir) {
    e.core.keymap =
        crate::app::shell::keymap::file::KeymapFile::load(dir.path().join("keymap.toml"));
}

fn placed(k: Key, place: Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: Some(place),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Holds the key at `place`, presses Up and lets go.
fn hold_up(e: &mut Editor, place: Key) {
    frame(e, vec![placed(place, place, true)]);
    frame(e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(e, vec![placed(place, place, false)]);
}

#[test]
fn a_slider_rebound_in_the_key_map_moves_by_its_new_key_alone() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "slider_keys:exposure",
            &[Chord::new(KeyCode::K, Mods::NONE)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    hold_up(&mut e, Key::E);
    assert!(
        close(e.core.document.edit.recipe().exposure, 0.),
        "E is no longer Exposure's"
    );
    hold_up(&mut e, Key::K);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1), "K is");
}

#[test]
fn a_slider_unbound_in_the_key_map_has_no_key() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core.keymap.set("slider_keys:dehaze", &[]).expect("set");
    e.view.slider_keys.on = true;
    hold_up(&mut e, Key::D);
    assert!(close(e.core.document.edit.recipe().effects.dehaze, 0.));
    // The others keep theirs.
    hold_up(&mut e, Key::H);
    assert!(e.core.document.edit.recipe().highlights > 0.);
}

#[test]
fn the_default_keys_are_the_letters_by_their_place() {
    use crate::app::shell::keymap::{KeyCode, KeyMatch, Mods};
    let defaults: Vec<(ParameterId, KeyCode)> = KEYS
        .iter()
        .map(|(b, id)| {
            let [d] = b.defaults else {
                panic!("one chord for {id:?}")
            };
            assert_eq!(
                (d.mods, d.matching),
                (Mods::NONE, KeyMatch::Place),
                "{id:?}"
            );
            (*id, d.keys[0])
        })
        .collect();
    use ParameterId as P;
    assert_eq!(
        defaults,
        [
            (P::Exposure, KeyCode::E),
            (P::Contrast, KeyCode::C),
            (P::Highlights, KeyCode::H),
            (P::Shadows, KeyCode::S),
            (P::Whites, KeyCode::W),
            (P::Blacks, KeyCode::B),
            (P::Temperature, KeyCode::T),
            (P::Tint, KeyCode::G),
            (P::Texture, KeyCode::X),
            (P::Clarity, KeyCode::L),
            (P::Dehaze, KeyCode::D),
            (P::Vibrance, KeyCode::V),
            (P::Saturation, KeyCode::A),
        ]
    );
}

#[test]
fn a_key_bound_with_cmd_steps_with_cmd_held() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "slider_keys:exposure",
            &[Chord::new(KeyCode::F9, Mods::CMD)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::F9, Modifiers::COMMAND)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::COMMAND)]);
    frame(
        &mut e,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., 1.),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::COMMAND,
        }],
    );
    frame(&mut e, vec![release(Key::F9)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.2));
}

#[test]
fn an_arrow_bound_to_a_slider_steps_the_held_one() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "slider_keys:contrast",
            &[Chord::new(KeyCode::ArrowRight, Mods::NONE)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    hold_up(&mut e, Key::E);
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowRight, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.exposure, 0.2));
    assert!(close(recipe.contrast, 0.));
}

#[test]
fn a_held_keys_repeat_that_is_a_tools_key_is_the_tools() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "crop:swap_orientation",
            &[Chord::new(KeyCode::E, Mods::SHIFT)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    e.core.document.edit.setup_mut().crop = [0.1, 0.2, 0.5, 0.6];
    e.view.toggle(Tool::Crop);
    frame(&mut e, vec![]);
    let crop = e.core.document.edit.recipe().crop;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![key(Key::E, true, true, Modifiers::SHIFT)]);
    frame(&mut e, vec![release(Key::E)]);
    assert_ne!(
        e.core.document.edit.recipe().crop,
        crop,
        "Shift+E swapped the crop"
    );
}

#[test]
fn slider_keys_hold_no_keys_while_they_cannot_act() {
    use crate::app::shell::keymap::Context;
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![]);
    let ctx = e.context.clone();
    assert!(e.live_keys(&ctx).has(Context::SliderKeys));
    e.onboarding.visible = true;
    assert!(!e.live_keys(&ctx).has(Context::SliderKeys));
}

#[test]
fn an_arrow_bound_to_a_slider_held_alone_moves_nothing() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "slider_keys:exposure",
            &[Chord::new(KeyCode::ArrowRight, Mods::NONE)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::ArrowRight, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![key(Key::ArrowRight, true, true, Modifiers::NONE)],
    );
    assert!(
        close(e.core.document.edit.recipe().exposure, 0.),
        "its own repeat"
    );
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::ArrowRight)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
}

#[test]
fn a_tools_arrow_stays_the_tools_while_a_key_is_held() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "crop:swap_orientation",
            &[Chord::new(KeyCode::ArrowRight, Mods::NONE)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    e.core.document.edit.setup_mut().crop = [0.1, 0.2, 0.5, 0.6];
    e.view.toggle(Tool::Crop);
    frame(&mut e, vec![]);
    let crop = e.core.document.edit.recipe().crop;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowRight, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
    assert_ne!(
        e.core.document.edit.recipe().crop,
        crop,
        "Right swapped the crop"
    );
}

#[test]
fn a_held_letters_repeat_with_cmd_runs_no_command_and_ends_the_step() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert!(e.view.slider_keys.held());
    // egui never saw E's press: it would take this repeat as Cmd+E's first.
    frame(&mut e, vec![press(Key::E, Modifiers::COMMAND)]);
    let left = e.context.input(|i| {
        i.events
            .iter()
            .any(|ev| matches!(ev, egui::Event::Key { key: Key::E, .. }))
    });
    assert!(!left, "the repeat is the mode's");
    assert!(!e.view.slider_keys.held(), "the step under way ended");
    frame(&mut e, vec![release(Key::E)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
}

#[test]
fn two_sliders_on_one_key_move_neither() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "slider_keys:exposure",
            &[Chord::new(KeyCode::C, Mods::NONE)],
        )
        .expect("set");
    e.view.slider_keys.on = true;
    hold_up(&mut e, Key::C);
    let recipe = e.core.document.edit.recipe();
    assert!(close(recipe.exposure, 0.) && close(recipe.contrast, 0.));
}

#[test]
fn a_window_opened_before_the_steps_apply_leaves_the_photo_alone() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    // The hook reads Up, then the frame opens Preferences (a native menu's
    // action) before the steps apply.
    let ctx = e.context.clone();
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(2400., 900.))),
        events: vec![press(Key::ArrowUp, Modifiers::NONE)],
        ..Default::default()
    };
    e.slider_key_input(&ctx, &mut input);
    e.open_preferences(crate::app::preferences::Tab::General);
    let mut output = ctx.run_ui(input, |ui| e.draw(ui));
    output.textures_delta.clear();
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
}

#[test]
fn an_arrow_held_past_its_letter_is_its_commands_again_once_the_mode_is_off() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowRight, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::E)]);
    assert!(
        !e.view.slider_keys.arrows.is_empty(),
        "the mode keeps Right"
    );
    e.view.slider_keys.on = false;
    frame(
        &mut e,
        vec![key(Key::ArrowRight, true, true, Modifiers::NONE)],
    );
    e.view.slider_keys.on = true;
    // Right's repeats reached Next photo while the mode was off: they still do.
    assert!(e.view.slider_keys.arrows.is_empty());
}

/// Develop with a photo and Slider Keys on, as the app draws it.
fn shot_window(e: &mut Editor, ctx: &egui::Context) {
    let mut ui = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("slider-keys-shot"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.content_rect()),
    );
    e.draw(&mut ui);
}

fn shot_setup(e: &mut Editor, shown: Option<(&str, &str)>) {
    e.core.module = crate::app::Module::Develop;
    e.onboarding.visible = false;
    e.core.document.metadata = Some(crate::app::testing::blue_image().metadata.clone());
    e.core.document.set_image(crate::app::testing::blue_image());
    e.view.slider_keys.on = true;
    // E held and moving Exposure: the label stays as set.
    if shown.is_some() {
        let keys = &mut e.view.slider_keys;
        keys.held = Some(Held {
            id: ParameterId::Exposure,
            place: crate::app::shell::keymap::KeyCode::E,
            chord: false,
        });
        keys.moving = Some(Target {
            id: ParameterId::Exposure,
            photo: None,
            mask: None,
            hold: 0,
        });
    }
    e.view.slider_keys.shown = shown.map(|(l, v)| (l.to_string(), v.to_string()));
}

/// The held slider's label over the photo, for a Basic slider and for a mask
/// with a long name, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_slider_keys_label() {
    for (name, label, value) in [
        ("slider-keys-label", "Exposure", "+0.33"),
        (
            "slider-keys-label-long-mask",
            "Evening sky over the old harbour, warmer Highlights",
            "-25",
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(1100., 700.),
            |e, _| shot_setup(e, Some((label, value))),
            shot_window,
        );
    }
}

/// The photo's menu with Slider Keys on, for `RAWMAKASE_UI_SHOTS`. The menu
/// opens on a click, which a shot can't make, so it is drawn here: the click
/// goes where the toolbar drew "Photo".
#[test]
fn shots_of_the_photo_menu_with_slider_keys_on() {
    let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1700., 900.))
        .with_pixels_per_point(2.)
        .wgpu()
        .build_ui_state(
            |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                    crate::app::ui::icons::install(ui.ctx());
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    shot_setup(&mut e, None);
                    // Room in the toolbar for the menu's "Photo", as with F7.
                    e.change_panels(crate::app::shell::panels::PanelChange::Toggle(
                        crate::app::shell::panels::WorkspacePanel::Left,
                    ));
                    e
                });
                shot_window(editor, ui.ctx());
            },
            None,
        );
    harness.run_steps(6);
    let photo = harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) if t.galley.text() == "Photo" => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("the photo's menu button");
    harness.hover_at(photo);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: photo,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(4);
    let image = harness.render().expect("wgpu could not draw the shot");
    std::fs::create_dir_all(&dir).expect("the shots folder");
    image
        .save(dir.join("slider-keys-photo-menu.png"))
        .expect("the shot");
}

#[test]
fn a_held_key_shows_its_slider_before_it_moves() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    let label = |texts: &Texts| texts.iter().any(|(t, ..)| t.starts_with("Whites  "));
    frame(&mut e, vec![press(Key::W, Modifiers::NONE)]);
    // egui sizes a new area in its first frame and draws it from the next.
    let texts = frame(&mut e, vec![]);
    assert!(label(&texts), "shown from the press");
    assert!(!e.view.slider_keys.held(), "no step under way");
    let texts = frame(&mut e, vec![release(Key::W)]);
    assert!(!label(&texts), "gone with the key");
    // In Masking, the mask's slider, by the mask's name.
    e.core.document.edit.change(None, |r| {
        r.masks.push(Default::default());
        r.masks[0].name = "Sky".into();
    });
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    frame(&mut e, vec![press(Key::C, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![]);
    assert!(drawn(&texts, "Sky Contrast  0"), "{texts:?}");
    frame(&mut e, vec![release(Key::C)]);
}

#[test]
fn the_status_bar_says_the_mode_is_on_and_nothing_once_off() {
    let mut e = develop();
    let said = |texts: &Texts, text: &str| texts.iter().any(|(t, ..)| t.contains(text));
    assert!(
        !said(&frame(&mut e, vec![]), "Slider Keys"),
        "nothing while off"
    );
    frame(&mut e, vec![press(Key::K, Modifiers::SHIFT)]);
    let texts = frame(&mut e, vec![release(Key::K)]);
    assert!(e.view.slider_keys.on);
    assert!(
        texts.iter().any(|(t, ..)| t == "Slider Keys On"),
        "{texts:?}"
    );
    frame(&mut e, vec![press(Key::K, Modifiers::SHIFT)]);
    let texts = frame(&mut e, vec![release(Key::K)]);
    assert!(!e.view.slider_keys.on);
    assert!(!said(&texts, "Slider Keys"), "{texts:?}");
}

fn pointer(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn steps_that_waited_for_a_drag_are_a_step_of_their_own() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    let texts = frame(&mut e, vec![]);
    let label = texts
        .iter()
        .find(|(t, ..)| t == "Contrast")
        .map(|(.., r)| *r)
        .unwrap();
    // The slider's rail is under its label.
    let at = Pos2::new(label.left() + 140., label.center().y + 22.);
    frame(
        &mut e,
        vec![egui::Event::PointerMoved(at), pointer(at, true)],
    );
    let to = at + Vec2::new(40., 0.);
    frame(&mut e, vec![egui::Event::PointerMoved(to)]);
    assert!(
        e.core.document.edit.recipe().contrast != 0.,
        "the drag moved Contrast"
    );
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    assert!(
        close(e.core.document.edit.recipe().exposure, 0.),
        "it waits for the drag"
    );
    frame(&mut e, vec![pointer(to, false), release(Key::E)]);
    frame(&mut e, vec![]);
    frame(&mut e, vec![]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    let steps = steps(&e);
    assert_eq!(steps.len(), 2, "{steps:?}");
}

#[test]
fn on_a_monochrome_photo_a_masks_temp_and_tint_move_and_the_photos_do_not() {
    let mut e = develop();
    if let Some(m) = e.core.document.metadata.as_mut() {
        m.monochrome = true;
    }
    e.view.slider_keys.on = true;
    frame(&mut e, vec![press(Key::T, Modifiers::NONE)]);
    frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::T)]);
    assert!(steps(&e).is_empty(), "{:?}", steps(&e));
    // The mask's Temp and Tint are on in its panel, as on a color photo.
    e.core
        .document
        .edit
        .change(None, |r| r.masks.push(Default::default()));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), None);
    for (k, label) in [(Key::T, "Mask Temp  +5"), (Key::G, "Mask Tint  +5")] {
        frame(&mut e, vec![press(k, Modifiers::NONE)]);
        let texts = frame(&mut e, vec![press(Key::ArrowUp, Modifiers::NONE)]);
        assert!(drawn(&texts, label), "{texts:?}");
        frame(&mut e, vec![release(k)]);
    }
    let adjust = e.core.document.edit.recipe().masks[0].adjust;
    assert!(adjust.temperature > 0., "{adjust:?}");
    assert!(adjust.tint > 0., "{adjust:?}");
}

/// The source of `file` in the dependency `package` this build uses, found with
/// `cargo metadata`.
fn dependency_source(package: &str, file: &str) -> String {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        // Only this platform's packages, which the build has already fetched,
        // so it works offline, as in a `cargo test --frozen` package build.
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
            "--filter-platform",
            "host-tuple",
        ])
        .current_dir(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&out.stdout).expect("its JSON");
    let manifest = metadata["packages"]
        .as_array()
        .expect("its packages")
        .iter()
        .find(|p| p["name"] == package)
        .and_then(|p| p["manifest_path"].as_str())
        .unwrap_or_else(|| panic!("{package} is a dependency"));
    let path = std::path::Path::new(manifest).with_file_name(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The part of `source` from `start` to the first `end` after it.
fn between<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("{start:?} is there"));
    let rest = &source[from..];
    &rest[..rest[start.len()..]
        .find(end)
        .map_or(rest.len(), |at| at + start.len())]
}

/// Slider Keys reads the keys in `raw_input_hook` (see the module's docs), which
/// relies on two things of eframe and egui-winit. This fails when an upgrade
/// changes either, so it is checked again rather than quietly broken:
/// eframe runs the hook on a frame's input before egui reads it, and egui-winit
/// gives every press and release of a key as a `Key` event, in the order they
/// came.
#[test]
fn eframe_runs_the_hook_before_egui_reads_a_frame_and_winit_gives_each_key_event() {
    let eframe = dependency_source("eframe", "src/native/epi_integration.rs");
    for (frame, run) in [
        (
            between(&eframe, "pub fn update(", "\n    }\n"),
            "self.egui_ctx.run_ui(raw_input",
        ),
        (
            between(&eframe, "pub fn update_logic_only(", "\n    }\n"),
            "self.egui_ctx.run_logic(&raw_input",
        ),
    ] {
        let hook = frame
            .find("self.prepare_raw_input(app, raw_input)")
            .unwrap_or_else(|| panic!("the frame runs the hook: {frame}"));
        let run = frame
            .find(run)
            .unwrap_or_else(|| panic!("egui reads the hooked input: {frame}"));
        assert!(hook < run, "the hook comes first: {frame}");
    }
    let prepare = between(&eframe, "fn prepare_raw_input(", "\n    }\n");
    assert!(
        prepare.contains("app.raw_input_hook(&self.egui_ctx, &mut raw_input);"),
        "{prepare}"
    );
    let winit = dependency_source("egui-winit", "src/lib.rs");
    let keyboard = between(&winit, "fn on_keyboard_input(", "\n    }\n");
    let push = "self.egui_input.events.push(egui::Event::Key {";
    assert!(
        between(keyboard, push, "});").contains("pressed,"),
        "{keyboard}"
    );
    let before = between(
        keyboard,
        "let pressed = *state == winit::event::ElementState::Pressed;",
        push,
    );
    // Only a press can end early, as a clipboard shortcut: a release always
    // comes as a Key event.
    let press_only = between(before, "if pressed {", "\n            }\n");
    let rest = before.replacen(press_only, "", 1);
    assert!(
        !rest.contains("return") && !rest.contains("!pressed"),
        "a press and a release are each a Key event: {keyboard}"
    );
}

/// A mask on a photo with Masking open, its Tone subsection folded, ready
/// for Slider Keys.
fn masking_with_tone_folded() -> Editor {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let mut e = develop();
    e.view.slider_keys.on = true;
    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
        name: "Face".into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    }];
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.select_mask(Some(0), Some(0));
    e.context.data_mut(|d| {
        d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
            crate::app::ui::widgets::collapsed_sections_id(),
        )
        .insert("Mask: Tone".into());
    });
    e
}

/// A step taken while the drawer is hidden doesn't open a subsection after
/// the photo changes or Masking is left: what it would reveal was that
/// photo's, and that visit's.
#[test]
fn a_hidden_step_opens_nothing_after_the_photo_or_masking_changes() {
    for (n, leave) in [
        // Another photo, which closes Masking, then Masking opened again.
        (|e: &mut Editor| {
            e.view.clear_document();
            e.view.set_tool(crate::app::develop::state::Tool::Mask);
            e.select_mask(Some(0), Some(0));
        }) as fn(&mut Editor),
        |e: &mut Editor| {
            e.view.set_tool(crate::app::develop::state::Tool::None);
            e.view.set_tool(crate::app::develop::state::Tool::Mask);
            e.select_mask(Some(0), Some(0));
        },
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = masking_with_tone_folded();
        frame(&mut e, vec![press(Key::F8, Modifiers::NONE)]);
        frame(&mut e, vec![release(Key::F8)]);
        assert!(!e.panel_shown(crate::app::shell::panels::WorkspacePanel::Right));
        frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
        frame(
            &mut e,
            vec![press(Key::ArrowUp, Modifiers::NONE), release(Key::E)],
        );
        frame(&mut e, vec![]);
        assert!(close(
            e.core.document.edit.recipe().masks[0].adjust.exposure,
            0.1
        ));
        leave(&mut e);
        frame(&mut e, vec![press(Key::F8, Modifiers::NONE)]);
        let texts = frame(&mut e, vec![release(Key::F8)]);
        assert!(e.panel_shown(crate::app::shell::panels::WorkspacePanel::Right));
        assert!(drawn(&texts, "New mask"), "the drawer is drawn, case {n}");
        assert!(!drawn(&texts, "Exposure"), "Tone stays folded, case {n}");
    }
}

/// A step's reveal is its mask's, not its place's: once that mask is
/// deleted, the mask now in its place doesn't open the subsection.
#[test]
fn a_hidden_step_opens_nothing_for_the_mask_taking_its_place() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let mut e = masking_with_tone_folded();
    e.core.document.edit.setup_mut().masks.push(MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    });
    e.select_mask(Some(0), Some(0));
    frame(&mut e, vec![press(Key::F8, Modifiers::NONE)]);
    frame(&mut e, vec![release(Key::F8)]);
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![press(Key::ArrowUp, Modifiers::NONE), release(Key::E)],
    );
    frame(&mut e, vec![]);
    assert!(close(
        e.core.document.edit.recipe().masks[0].adjust.exposure,
        0.1
    ));
    // Face goes; Sky takes its place, and is selected.
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    e.select_mask(Some(0), Some(0));
    frame(&mut e, vec![press(Key::F8, Modifiers::NONE)]);
    let texts = frame(&mut e, vec![release(Key::F8)]);
    assert_eq!(e.core.document.edit.recipe().masks[0].name, "Sky");
    assert!(drawn(&texts, "New mask"), "the drawer is drawn");
    assert!(!drawn(&texts, "Exposure"), "Tone stays folded");
}

/// A quick step on a mask's slider in a folded subsection opens it, though
/// the letter is let go in the frame its arrow came in, before the drawer
/// draws again.
#[test]
fn a_quick_step_opens_the_masks_folded_subsection() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let mut e = develop();
    e.view.slider_keys.on = true;
    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
        name: "Face".into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    }];
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.select_mask(Some(0), Some(0));
    e.context.data_mut(|d| {
        d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
            crate::app::ui::widgets::collapsed_sections_id(),
        )
        .insert("Mask: Tone".into());
    });
    let texts = frame(&mut e, vec![]);
    assert!(!drawn(&texts, "Exposure"), "Tone starts folded");
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(
        &mut e,
        vec![press(Key::ArrowUp, Modifiers::NONE), release(Key::E)],
    );
    let texts = frame(&mut e, vec![]);
    assert!(close(
        e.core.document.edit.recipe().masks[0].adjust.exposure,
        0.1
    ));
    assert!(drawn(&texts, "Exposure"), "Tone opened for the step");
}

#[test]
fn a_held_letter_drags_vertically_on_the_photo_as_one_history_step() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![]);
    let start = e.view.viewport_rect.expect("viewport drawn").center();
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![pointer(start, true)]);
    assert!(e.view.slider_keys.dragging());
    // Up 4 pt moves smoothly by a quarter step (+0.025 EV), not jumping by 0.1.
    let subtle = start - Vec2::new(0., 4.);
    frame(&mut e, vec![egui::Event::PointerMoved(subtle)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.025));
    // Up another 28 pt = 2.0 normal steps total (+0.20 EV).
    let up = subtle - Vec2::new(0., 28.);
    frame(&mut e, vec![egui::Event::PointerMoved(up)]);
    // Down 16 pt with Alt = 1 fine step (-0.02 EV).
    let down = up + Vec2::new(0., 16.);
    frame(
        &mut e,
        vec![
            egui::Event::ModifiersChanged(Modifiers::ALT),
            egui::Event::PointerMoved(down),
        ],
    );
    // Up 16 pt with Shift = 1 large step (+0.33 EV).
    let high = down - Vec2::new(0., 16.);
    frame(
        &mut e,
        vec![
            egui::Event::ModifiersChanged(Modifiers::SHIFT),
            egui::Event::PointerMoved(high),
        ],
    );
    assert!(close(e.core.document.edit.recipe().exposure, 0.51));
    assert!(steps(&e).is_empty(), "still held");
    frame(
        &mut e,
        vec![
            egui::Event::ModifiersChanged(Modifiers::NONE),
            pointer(high, false),
        ],
    );
    assert!(!e.view.slider_keys.dragging());
    frame(&mut e, vec![release(Key::E)]);
    assert_eq!(steps(&e), [("Exposure".to_string(), "+0.51".to_string())]);
    e.undo();
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
}

#[test]
fn releasing_the_letter_mid_drag_stops_stepping_and_consumes_the_release() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![]);
    let start = e.view.viewport_rect.expect("viewport drawn").center();
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![pointer(start, true)]);
    let p1 = start - Vec2::new(0., 16.);
    frame(&mut e, vec![egui::Event::PointerMoved(p1)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    // Releasing the letter commits the step and stops further drag steps.
    frame(&mut e, vec![release(Key::E)]);
    assert!(!e.view.slider_keys.dragging());
    assert_eq!(steps(&e), [("Exposure".to_string(), "+0.10".to_string())]);
    let p2 = p1 - Vec2::new(0., 32.);
    frame(&mut e, vec![egui::Event::PointerMoved(p2)]);
    assert!(close(e.core.document.edit.recipe().exposure, 0.1));
    // Matching primary release clears the drag cleanly.
    frame(&mut e, vec![pointer(p2, false)]);
    assert!(e.view.slider_keys.drag.is_none());
}

#[test]
fn a_held_letter_drags_a_selected_masks_exposure_without_moving_the_mask() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let mut e = develop();
    e.view.slider_keys.on = true;
    let initial_shape = MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.25, 0.25],
        feather: 0.5,
        angle: 0.,
    };
    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
        name: "Radial".into(),
        components: vec![MaskComponent::new(initial_shape.clone())],
        ..Default::default()
    }];
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), Some(0));
    frame(&mut e, vec![]);
    let start = e.view.viewport_rect.expect("viewport drawn").center();
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![pointer(start, true)]);
    let down = start + Vec2::new(0., 32.);
    frame(&mut e, vec![egui::Event::PointerMoved(down)]);
    frame(&mut e, vec![pointer(down, false), release(Key::E)]);
    let mask = &e.core.document.edit.recipe().masks[0];
    assert!(close(mask.adjust.exposure, -0.2));
    assert_eq!(mask.components[0].shape, initial_shape);
}

#[test]
fn unbound_mask_shortcuts_work_when_bound() {
    use crate::app::shell::keymap::{Chord, KeyCode, Mods};
    use crate::model::masks::MaskShape;
    let dir = tempfile::tempdir().expect("a folder");
    let mut e = develop();
    with_keymap(&mut e, &dir);
    e.core
        .keymap
        .set(
            "mask:new_luminance_range",
            &[Chord::new(KeyCode::F6, Mods::NONE)],
        )
        .expect("set luminance");
    e.core
        .keymap
        .set("mask:invert", &[Chord::new(KeyCode::F7, Mods::NONE)])
        .expect("set invert");
    e.core
        .keymap
        .set("mask:new_object", &[Chord::new(KeyCode::F8, Mods::NONE)])
        .expect("set object");

    e.core
        .keymap
        .set(
            "mask:new_entire_image",
            &[Chord::new(KeyCode::F9, Mods::NONE)],
        )
        .expect("set entire image");

    // Luminance range opens Masking and creates a LuminanceRange mask.
    frame(
        &mut e,
        vec![press(Key::F6, Modifiers::NONE), release(Key::F6)],
    );
    assert!(e.view.is(Tool::Mask));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(matches!(
        e.core.document.edit.recipe().masks[0].components[0].shape,
        MaskShape::LuminanceRange { .. }
    ));
    assert!(!e.core.document.edit.recipe().masks[0].invert);

    // Invert toggles the selected mask's invert flag and records an undoable edit.
    frame(
        &mut e,
        vec![press(Key::F7, Modifiers::NONE), release(Key::F7)],
    );
    assert!(e.core.document.edit.recipe().masks[0].invert);
    e.undo();
    assert!(!e.core.document.edit.recipe().masks[0].invert);

    // Entire image makes its mask at once, as luminance range does.
    frame(
        &mut e,
        vec![press(Key::F9, Modifiers::NONE), release(Key::F9)],
    );
    assert_eq!(
        e.core.document.edit.recipe().masks[1].components[0].shape,
        MaskShape::EntireImage
    );
    e.undo();

    // Object mask opens Masking and warns when unavailable (no catalog photo here).
    e.view.set_tool(Tool::None);
    frame(
        &mut e,
        vec![press(Key::F8, Modifiers::NONE), release(Key::F8)],
    );
    assert!(e.view.is(Tool::Mask));
    assert!(
        !e.core.messages.entries().is_empty(),
        "unavailable AI mask reports a message"
    );
}

#[test]
fn tablet_pen_cancel_ends_drag_without_moving_the_slider() {
    let mut e = develop();
    e.view.slider_keys.on = true;
    frame(&mut e, vec![]);
    let start = e.view.viewport_rect.expect("viewport drawn").center();
    frame(&mut e, vec![press(Key::E, Modifiers::NONE)]);
    frame(&mut e, vec![pointer(start, true)]);
    assert!(e.view.slider_keys.dragging());
    // Wayland stylus cancel injects PointerMoved(TABLET_CANCEL_POS) + release.
    frame(
        &mut e,
        vec![
            egui::Event::PointerMoved(TABLET_CANCEL_POS),
            pointer(start, false),
        ],
    );
    assert!(!e.view.slider_keys.dragging());
    assert!(e.view.slider_keys.drag.is_none());
    assert!(close(e.core.document.edit.recipe().exposure, 0.));
    frame(&mut e, vec![release(Key::E)]);
    assert!(steps(&e).is_empty());
}

#[test]
fn camera_thumbnail_updates_viewport_rect_from_side_by_side() {
    use crate::app::develop::before_after::{Axis, Compare};
    let mut e = develop();
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    frame(&mut e, vec![]);
    let half = e.view.viewport_rect.expect("side-by-side viewport drawn");
    e.view.compare = Compare::CameraThumbnail;
    frame(&mut e, vec![]);
    let full = e.view.viewport_rect.expect("thumbnail viewport drawn");
    assert!(
        full.width() > half.width() * 1.5,
        "CameraThumbnail should update viewport_rect from half ({}) to full ({})",
        half.width(),
        full.width()
    );
}
