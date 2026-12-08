//! Editor tests of Auto for one slider: a Shift-double-click on a slider Auto sets,
//! driven through whole frames of the window as a person would.
use crate::app::testing::*;
use crate::app::*;
use crate::model::params::ParameterId;
use eframe::egui::{Modifiers, Pos2, Rect, Vec2};
use std::sync::atomic::AtomicBool;

struct Window {
    ctx: egui::Context,
    e: Editor,
    time: f64,
}
impl Window {
    fn new(setup: impl FnOnce(&mut Recipe)) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let (mut e, _) = editor_with_blue_photo(&ctx, Default::default(), true);
        e.core.module = Module::Develop;
        e.onboarding.visible = false;
        setup(e.core.document.edit.setup_mut());
        let mut w = Self { ctx, e, time: 0. };
        w.wait(0.1);
        w.wait(0.1);
        w
    }
    fn frame(&mut self, after: f64, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        self.time += after;
        let mut output = self.ctx.clone().run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 4000.))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| self.e.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }
    fn wait(&mut self, after: f64) -> egui::accesskit::TreeUpdate {
        self.frame(after, vec![])
    }
    /// The middle of slider `name`'s number field: the topmost, Basic's, where
    /// another panel has one of the same name (Detail's Contrast).
    fn number(&mut self, name: &str) -> Pos2 {
        let tree = self.wait(0.1);
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .filter(|n| n.role() == egui::accesskit::Role::SpinButton && n.label() == Some(name))
            .map(centre)
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("no slider {name}"))
    }
    /// Slider `name`'s label, at its row's left.
    fn label(&mut self, name: &str) -> Pos2 {
        self.number(name) - Vec2::new(180., 0.)
    }
    /// Its rail, under the label.
    fn rail(&mut self, name: &str) -> Pos2 {
        self.label(name) + Vec2::new(60., 14.)
    }
    /// A double-click at `at` with `modifiers` held, ending on the frame of the
    /// last release: an estimate started then cannot have landed yet.
    fn double_click(&mut self, at: Pos2, modifiers: Modifiers) {
        self.double_click_then(at, modifiers, vec![]);
    }
    /// [`Self::double_click`] with `after` in the frame of the last release.
    fn double_click_then(&mut self, at: Pos2, modifiers: Modifiers, after: Vec<egui::Event>) {
        self.frame(
            0.1,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(at),
            ],
        );
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.frame(0.01, vec![button(true)]);
        self.frame(0.01, vec![button(false)]);
        self.frame(0.01, vec![button(true)]);
        let mut last = vec![button(false)];
        last.extend(after);
        self.frame(0.01, last);
    }
    /// Frames until Auto's estimate has landed.
    fn settle(&mut self) {
        let start = std::time::Instant::now();
        while self.e.core.document.auto.is_running() {
            assert!(start.elapsed().as_secs() < 60, "Auto did not finish");
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.wait(0.01);
        }
        self.wait(0.01);
    }
    fn recipe(&self) -> &Recipe {
        self.e.core.document.edit.recipe()
    }
    fn steps(&self) -> Vec<(String, String)> {
        let (steps, _) = self.e.core.document.edit.history().steps();
        steps
            .iter()
            .map(|s| (s.name.clone(), s.value.clone()))
            .collect()
    }
}

/// What Auto (the Basic panel's button) sets the open photo to.
fn auto_tone(w: &Window) -> Recipe {
    let image = w.e.core.document.full().expect("decoded").clone();
    let never = AtomicBool::new(false);
    crate::develop::auto_tone(&image, w.recipe(), rawmakase_cancel::Cancel::new(&never))
        .expect("estimate")
}

#[test]
fn shift_double_clicking_a_tone_label_sets_its_auto_value_alone() {
    let mut w = Window::new(|r| {
        r.whites = 0.1;
        r.exposure = 0.5;
    });
    let auto = auto_tone(&w);
    assert!(
        (auto.whites - 0.1).abs() > 0.01,
        "Auto's Whites, {}, must differ to show",
        auto.whites
    );
    let at = w.label("Whites");
    w.double_click(at, Modifiers::SHIFT);
    assert_eq!(w.recipe().whites, 0.1, "never reset on the way");
    w.settle();
    let r = w.recipe().clone();
    assert_eq!(r.whites, auto.whites);
    assert_eq!(r.exposure, 0.5, "the other sliders stay");
    assert_eq!(r.vibrance, 0.);
    assert!(!w.e.auto_in_effect(), "Auto as a whole was not applied");
    let shown = crate::model::params::format_value(f64::from(auto.whites * 100.), 0, true);
    assert_eq!(w.steps(), [("Auto Whites".into(), shown)]);
    w.e.undo();
    assert_eq!(w.recipe().whites, 0.1);
}

#[test]
fn shift_double_clicking_a_rail_sets_its_auto_value_alone() {
    let mut w = Window::new(|r| r.contrast = -0.2);
    let auto = auto_tone(&w);
    let at = w.rail("Exposure");
    w.double_click(at, Modifiers::SHIFT);
    assert_eq!(w.recipe().exposure, 0., "the first click leaves the knob");
    w.settle();
    let r = w.recipe();
    assert_eq!(r.exposure, auto.exposure);
    assert_eq!(r.contrast, -0.2);
    assert_eq!(w.steps().len(), 1, "Auto's step alone: {:?}", w.steps());
    w.e.undo();
    assert_eq!(w.recipe().exposure, 0.);
}

#[test]
fn shift_let_go_in_the_frame_of_the_release_still_asks_for_auto() {
    let mut w = Window::new(|r| r.whites = 0.1);
    let at = w.label("Whites");
    w.double_click_then(
        at,
        Modifiers::SHIFT,
        vec![egui::Event::ModifiersChanged(Modifiers::NONE)],
    );
    assert!(w.e.core.document.auto.is_running());
    assert_eq!(w.recipe().whites, 0.1);
}

#[test]
fn every_slider_auto_sets_answers_a_shift_double_click() {
    for id in [
        ParameterId::Exposure,
        ParameterId::Contrast,
        ParameterId::Highlights,
        ParameterId::Shadows,
        ParameterId::Whites,
        ParameterId::Blacks,
        ParameterId::Vibrance,
        ParameterId::Saturation,
    ] {
        let mut w = Window::new(|_| {});
        // Read through the setting's own field, not `AutoSlider`'s mapping.
        let mut expected = w.recipe().clone();
        *id.value_mut(&mut expected) = *id.value_mut(&mut auto_tone(&w));
        let at = w.label(id.descriptor().label);
        w.double_click(at, Modifiers::SHIFT);
        assert!(w.e.core.document.auto.is_running(), "{id:?}");
        w.settle();
        assert_eq!(*w.recipe(), expected, "{id:?} alone");
    }
}

#[test]
fn a_shift_double_click_on_a_slider_auto_does_not_set_still_resets_it() {
    let mut w = Window::new(|r| r.effects.clarity = 0.3);
    let at = w.label("Clarity");
    w.double_click(at, Modifiers::SHIFT);
    assert!(!w.e.core.document.auto.is_running());
    assert_eq!(w.recipe().effects.clarity, 0.);
}

#[test]
fn a_plain_double_click_on_a_tone_slider_still_resets_it() {
    let mut w = Window::new(|r| r.whites = 0.1);
    let at = w.label("Whites");
    w.double_click(at, Modifiers::NONE);
    assert!(!w.e.core.document.auto.is_running());
    assert_eq!(w.recipe().whites, 0.);
}
