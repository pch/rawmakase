//! Editor tests of `clipping`: the whole editor driven through its frames.
use crate::app::*;

#[test]
fn j_toggles_both_clipping_warnings_but_not_while_typing() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut text = String::new();
    let j = || egui::Event::Key {
        key: egui::Key::J,
        physical_key: Some(egui::Key::J),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let mut frame = |events: Vec<egui::Event>, typing: bool, e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                if typing {
                    ui.text_edit_singleline(&mut text).request_focus();
                }
                e.develop_shortcuts(&ctx);
            },
        );
        output.textures_delta.clear();
    };
    frame(vec![], false, &mut e);
    frame(vec![j()], false, &mut e);
    let both = crate::rendered::ClipOverlay {
        shadows: true,
        highlights: true,
        threshold: None,
    };
    assert_eq!(e.view.clipping.overlay(), both);
    // A J typed into a field stays there.
    frame(vec![], true, &mut e);
    frame(vec![j()], true, &mut e);
    assert_eq!(e.view.clipping.overlay(), both);
    frame(vec![], false, &mut e);
    frame(vec![j()], false, &mut e);
    assert_eq!(
        e.view.clipping.overlay(),
        crate::rendered::ClipOverlay::NONE
    );
}

#[test]
fn a_hovered_clipping_triangle_shows_its_warning_until_the_pointer_leaves() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let frame = e.begin_edit_frame();
    // As the histogram does while its highlight triangle is under the pointer.
    e.view
        .clipping
        .set_hover(Some(crate::app::develop::clipping::ClipSide::Highlights));
    e.finish_edit_frame(frame, &ctx);
    assert!(e.view.clipping.overlay().highlights);
    // The next frame draws no hovered triangle: the warning goes, and nothing
    // was turned on.
    let frame = e.begin_edit_frame();
    e.finish_edit_frame(frame, &ctx);
    assert_eq!(
        e.view.clipping.overlay(),
        crate::rendered::ClipOverlay::NONE
    );
}

/// The whole window, its pointer and its modifier keys, for pressing a slider's
/// rail with Alt held.
struct Window {
    ctx: egui::Context,
    e: Editor,
    modifiers: egui::Modifiers,
}
impl Window {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.module = Module::Develop;
        e.onboarding.visible = false;
        let mut w = Self {
            ctx,
            e,
            modifiers: egui::Modifiers::NONE,
        };
        w.frame(vec![]);
        w.frame(vec![]);
        w
    }
    fn frame(&mut self, mut events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        events.insert(0, egui::Event::ModifiersChanged(self.modifiers));
        let mut output = self.ctx.clone().run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 4000.),
                )),
                events,
                ..Default::default()
            },
            |ui| self.e.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }
    /// A point on the rail of slider `name`, a little left of its middle.
    fn rail(&mut self, name: &str) -> egui::Pos2 {
        use crate::app::ui::widgets::{SLIDER_LABEL, SLIDER_ROW};
        let tree = self.frame(vec![]);
        let b = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == egui::accesskit::Role::SpinButton && n.label() == Some(name))
            .and_then(|n| n.bounds())
            .unwrap_or_else(|| panic!("no slider {name}"));
        egui::Pos2::new(
            b.x0 as f32 - 100.,
            b.y0 as f32 + SLIDER_LABEL + (SLIDER_ROW - SLIDER_LABEL) / 2.,
        )
    }
    fn button(&mut self, at: egui::Pos2, pressed: bool) {
        self.frame(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: self.modifiers,
            },
        ]);
    }
    fn threshold(&self) -> Option<crate::rendered::ClipSide> {
        self.e.view.clipping.overlay().threshold
    }
}

/// Lightroom's threshold view: Alt held on Exposure, Highlights or Whites shows
/// the highlights' clipping, on Shadows or Blacks the shadows', while the
/// slider is held and Alt is down, and on the edit alone. The slider still
/// moves, and other sliders, or no Alt, show nothing.
#[test]
fn alt_on_a_tone_slider_shows_its_threshold_view_while_held() {
    use crate::rendered::ClipSide;
    let mut w = Window::new();
    let exposure = w.rail("Exposure");
    w.modifiers = egui::Modifiers::ALT;
    w.button(exposure, true);
    assert_eq!(w.threshold(), Some(ClipSide::Highlights));
    assert_eq!(
        w.e.view.clipping.warnings(),
        crate::rendered::ClipOverlay::NONE
    );
    w.frame(vec![egui::Event::PointerMoved(
        exposure + egui::vec2(20., 0.),
    )]);
    assert_eq!(w.threshold(), Some(ClipSide::Highlights), "while dragged");
    assert_ne!(w.e.document.edit.recipe().exposure, 0., "the slider moves");
    // Alt let go mid-drag: the photo shows again, the drag goes on.
    w.modifiers = egui::Modifiers::NONE;
    w.frame(vec![egui::Event::PointerMoved(
        exposure + egui::vec2(30., 0.),
    )]);
    assert_eq!(w.threshold(), None);
    w.button(exposure + egui::vec2(30., 0.), false);
    assert_eq!(w.threshold(), None);

    let blacks = w.rail("Blacks");
    w.modifiers = egui::Modifiers::ALT;
    w.button(blacks, true);
    assert_eq!(w.threshold(), Some(ClipSide::Shadows));
    w.button(blacks, false);
    assert_eq!(w.threshold(), None, "gone once released");

    let contrast = w.rail("Contrast");
    w.button(contrast, true);
    assert_eq!(w.threshold(), None, "Contrast has none");
    w.button(contrast, false);

    w.modifiers = egui::Modifiers::NONE;
    w.button(exposure, true);
    assert_eq!(w.threshold(), None, "nor a plain drag");
    w.button(exposure, false);
}
