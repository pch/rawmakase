//! Lightroom's Targeted Adjustment Tool for the Tone Curve, the Color Mixer's HSL
//! sliders and the B&W mix: a drag up or down on the photo moves the sliders that
//! change the color where it started (`develop::targeted`). The color is sampled off
//! the UI thread as the drag starts; what is dragged before it arrives is applied
//! when it does. Each drag is one History step; Esc or the panel's target button puts
//! the tool away.
use crate::app::Module;
use crate::app::develop::state::Tool;
use crate::app::ui::design::{Tone, radius};
use crate::app::ui::icons::{self, Icon};
use crate::app::{Editor, history::Step, ui::theme};
use crate::color::curve::MAX_POINTS;
use crate::develop::targeted::{
    CurveMode, DRAG_RATE, HslChannel, Target, TargetAction, TargetSample, TargetWeights,
    curve_input_value,
};
use crate::model::recipe::Recipe;
use crate::model::recipe::Treatment;
use eframe::egui::{self, Color32, Rect, Sense, Vec2};
use rawmakase_cancel::Cancel;

/// A drag with the tool, from the press to the sample's arrival or the release,
/// whichever comes last.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct TargetDrag {
    target: Target,
    /// Which curve in the Tone Curve panel was open when the drag started.
    curve_mode: CurveMode,
    /// Where it started, in the photo's screen rectangle (0–1).
    at: [f32; 2],
    /// The edit when it started, which the sliders move from.
    start: Recipe,
    /// The edit as the drag last left it; anything else changing it ends the drag.
    last: Recipe,
    /// Points dragged up (down is negative).
    travel: f32,
    /// How the drag moves its controls, once the sample is in.
    action: Option<TargetAction>,
    /// For a Tone Curve drag, the sampled pixel's input on `curve_mode`'s curve
    /// ([`curve_input_value`]), once the sample is in. The panel marks it there for the
    /// whole drag, wherever the pointer goes.
    grabbed: Option<f32>,
    pointer: Pointer,
}

/// A Tone Curve drag under way, as the panel shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct CurveGrab {
    /// The curve that was open when the drag started.
    pub(in crate::app) mode: CurveMode,
    /// The grabbed pixel's input on that curve ([`curve_input_value`]).
    pub(in crate::app) input: f32,
    pub(in crate::app) action: TargetAction,
}

/// Whether the drag's button is still down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    Down,
    Released,
}

impl TargetDrag {
    /// The sliders the drag moves, for the panel to highlight, once known.
    pub(in crate::app) fn weights(&self) -> Option<&TargetWeights> {
        self.action.as_ref().and_then(TargetAction::weights)
    }
}

impl Editor {
    /// Which curve is open in the Tone Curve panel.
    pub(in crate::app) fn active_curve_mode(&self) -> CurveMode {
        if self.view.parametric_curve {
            CurveMode::Parametric
        } else {
            CurveMode::Point(self.view.selected_curve.min(3))
        }
    }
    /// Which Edit category hosts the controls `target` moves.
    fn targeted_category(target: Target) -> crate::model::panels::EditCategory {
        match target {
            Target::ToneCurve => crate::model::panels::EditCategory::Basic,
            Target::Hsl(_) | Target::BlackWhite => crate::model::panels::EditCategory::Color,
        }
    }
    /// Opens the tool for `target`, or puts it away when it is open, and shows the
    /// controls it moves.
    pub(in crate::app) fn toggle_targeted(&mut self, target: Target) {
        if !self.targeted_available(target) {
            let text: String = match target {
                Target::BlackWhite => "The B&W mix adjusts black & white photos".into(),
                _ => "The Color Mixer adjusts color photos; this one is black & white".into(),
            };
            self.core.messages.warn(text);
            return;
        }
        self.view.toggle(Tool::Targeted(target));
        if self.view.is(Tool::Targeted(target)) {
            let category = Self::targeted_category(target);
            if self.panel_shown(crate::app::shell::panels::WorkspacePanel::Right) {
                // Reveal the targeted sliders (folding Presets / Looks / History and
                // unfolding Adjustments) when the right panel is visible; leave
                // hidden panels, Tab restore, and whole-window mode untouched when
                // it is not.
                self.show_develop_edit_category(category);
            } else {
                self.set_edit_category(category);
            }
            match target {
                // Keep whichever curve (Parametric or Point, and its channel) is open.
                Target::ToneCurve => {}
                Target::Hsl(channel) => {
                    self.view.mixer_tab = crate::app::develop::state::MixerTab::Mixer;
                    self.view.mixer_color = false;
                    // All shows every channel already.
                    if self.view.mixer_adjust != 3 {
                        self.view.mixer_adjust = channel.index();
                    }
                }
                Target::BlackWhite => {}
            }
        }
    }
    /// Whether the panel `target` adjusts is the one this photo shows.
    pub(in crate::app) fn targeted_available(&self, target: Target) -> bool {
        let r = self.core.document.edit.recipe();
        let black_white = r.treatment() == Treatment::BlackWhite;
        match target {
            Target::ToneCurve => true,
            Target::Hsl(_) => !black_white,
            Target::BlackWhite => black_white,
        }
    }
    /// Whether the controls `target` moves are on show: either curve in the Tone
    /// Curve panel, or the HSL view with its channel, inside its Edit category
    /// and not behind a visible Presets / Looks / History panel.
    fn targeted_shown(&self, target: Target) -> bool {
        if (self.panel_shown(crate::app::shell::panels::WorkspacePanel::Right)
            && self.panel_shown(crate::app::shell::panels::WorkspacePanel::Presets))
            || self.core.panels.edit_category != Self::targeted_category(target)
        {
            return false;
        }
        let v = &self.view;
        match target {
            Target::ToneCurve => true,
            Target::Hsl(channel) => {
                v.mixer_tab == crate::app::develop::state::MixerTab::Mixer
                    && !v.mixer_color
                    && (v.mixer_adjust == 3 || v.mixer_adjust == channel.index())
            }
            Target::BlackWhite => true,
        }
    }
    /// Puts the tool away when its sliders are no longer shown (the Library, a
    /// conversion to or from black & white, another view of the panel), and drops a
    /// drag it leaves behind, or one for another target.
    pub(in crate::app) fn keep_targeted_tool(&mut self) {
        // Before shown: a drag still waiting for its sample is dropped.
        if self.view.compare.shows_before() && self.view.targeted.is_some() {
            self.view.targeted = None;
            self.core.document.targeted_pick.invalidate();
        }
        if let Tool::Targeted(target) = self.view.tool()
            && (self.core.module == Module::Library
                || !self.targeted_available(target)
                || !self.targeted_shown(target))
        {
            self.view.set_tool(Tool::None);
        }
        let current = match self.view.tool() {
            Tool::Targeted(target) => Some(target),
            _ => None,
        };
        let curve_mode = self.active_curve_mode();
        if self.view.targeted.as_ref().is_some_and(|d| {
            Some(d.target) != current
                || (d.target == Target::ToneCurve && d.curve_mode != curve_mode)
        }) {
            self.view.targeted = None;
            self.core.document.targeted_pick.invalidate();
        }
    }
    /// The tool over the photo in `rect`: a press starts a drag and samples the color
    /// there; dragging moves the sliders.
    pub(in crate::app) fn targeted_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: Rect,
        target: Target,
    ) {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let origin = ui.input(|i| i.pointer.press_origin());
        if response.drag_started()
            && let Some(origin) = origin.filter(|p| rect.contains(*p))
        {
            let at = [
                (origin.x - rect.left()) / rect.width(),
                (origin.y - rect.top()) / rect.height(),
            ];
            self.start_targeted_drag(target, at);
        }
        if response.dragged() {
            self.drag_targeted(-response.drag_delta().y);
        }
        if response.drag_stopped() {
            // Travel made while the sample was on its way lands even without a last move.
            self.drag_targeted(0.);
            self.release_targeted();
        }
        if let Some(drag) = &self.view.targeted {
            let at = rect.min + Vec2::new(drag.at[0], drag.at[1]) * rect.size();
            icons::paint_at(
                ui.painter(),
                Icon::Crosshair,
                at + Vec2::splat(1.),
                18.,
                Color32::from_black_alpha(140),
            );
            icons::paint_at(ui.painter(), Icon::Crosshair, at, 18., Color32::WHITE);
        }
    }
    /// Starts a drag at `at` (0–1) of the shown photo, sampling the color there.
    fn start_targeted_drag(&mut self, target: Target, at: [f32; 2]) {
        self.view.targeted = Some(TargetDrag {
            target,
            curve_mode: self.active_curve_mode(),
            at,
            start: self.core.document.edit.recipe().clone(),
            last: self.core.document.edit.recipe().clone(),
            travel: 0.,
            action: None,
            grabbed: None,
            pointer: Pointer::Down,
        });
        let Some(im) = self.core.document.full().cloned() else {
            self.view.targeted = None;
            return;
        };
        let (generation, cancel) = self.core.document.targeted_pick.start();
        let id = self.core.document.load_id();
        let sampled = self.core.document.edit.recipe().clone();
        let on_panic = sampled.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let [u, v] = at;
                let result = crate::develop::quality::targeted_sample(
                    &im,
                    &sampled,
                    u,
                    v,
                    Cancel::new(&cancel),
                )
                .map_err(|e| format!("Cannot sample the photo: {e:#}"));
                let _ = tx.send(crate::app::worker::Event::TargetedSample {
                    id,
                    generation,
                    sampled: Box::new(sampled),
                    result,
                });
            },
            // A panic still sends a result, so the drag does not wait for it.
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::TargetedSample {
                    id,
                    generation,
                    sampled: Box::new(on_panic),
                    result: Err("Cannot sample the photo: sampling failed unexpectedly".to_owned()),
                });
            },
        );
    }
    /// The pointer moved `up` points up during the drag: the sliders follow, once
    /// the sample is in. Part of the pointer gesture, so one History step.
    fn drag_targeted(&mut self, up: f32) {
        let Some(drag) = &mut self.view.targeted else {
            return;
        };
        // Changed by something else (Auto finishing, say): the sample no longer holds.
        if *self.core.document.edit.recipe() != drag.last {
            self.view.targeted = None;
            return;
        }
        drag.travel += up;
        if let Some(action) = drag.action.filter(|a| !a.is_empty()) {
            let start = drag.start.clone();
            let amount = drag.travel * DRAG_RATE;
            let mut draft = self.core.document.edit.recipe().clone();
            action.apply(&start, amount, &mut draft);
            if draft != *self.core.document.edit.recipe() {
                let (name, value) = action.step(&draft);
                self.edit_gesture(
                    crate::app::develop::gestures::id::TARGETED_DRAG,
                    crate::app::develop::gestures::HoldKind::Pointer,
                    Some(crate::app::history::Step::new(name, value)),
                    |r| *r = draft,
                );
            }
            if let Some(drag) = &mut self.view.targeted {
                drag.last = self.core.document.edit.recipe().clone();
            }
        }
    }
    /// Ends a drag whose button came up elsewhere (Space or Before took over).
    pub(in crate::app) fn end_targeted_drag(&mut self) {
        self.drag_targeted(0.);
        self.release_targeted();
    }
    /// The button is up. A drag whose sample is in is done (the gesture records it);
    /// one still waiting is finished when the sample arrives.
    fn release_targeted(&mut self) {
        match &mut self.view.targeted {
            Some(drag) if drag.action.is_none() => drag.pointer = Pointer::Released,
            _ => {
                self.view.targeted = None;
                self.release_gesture(crate::app::develop::gestures::id::TARGETED_DRAG);
            }
        }
    }
    /// The sample for the drag under way: it now moves the sliders, or, when the
    /// button is already up, its whole travel is applied as one History step.
    pub(in crate::app) fn targeted_sample_ready(
        &mut self,
        sampled: &Recipe,
        result: Result<TargetSample, String>,
    ) {
        self.core.document.targeted_pick.invalidate();
        // Only where the edit is shown and can be adjusted.
        if self.core.module == Module::Library || self.view.compare.shows_before() {
            self.view.targeted = None;
            return;
        }
        let Some(drag) = &mut self.view.targeted else {
            return;
        };
        // Taken from the edit the drag started on, and nothing (Auto finishing, say)
        // has changed it since.
        if *sampled != drag.start || *self.core.document.edit.recipe() != drag.start {
            self.view.targeted = None;
            return;
        }
        let sample = match result {
            Ok(sample) => sample,
            Err(e) => {
                self.core.messages.fail(e);
                self.view.targeted = None;
                return;
            }
        };
        let action = TargetAction::new(drag.target, drag.curve_mode, &sample, sampled);
        match action {
            TargetAction::CurveFull => self.core.messages.warn(format!(
                "The curve already has {MAX_POINTS} points: drag on a tone near one to move it"
            )),
            _ if action.is_empty() => self
                .core
                .messages
                .warn("Nothing to adjust there: drag over a colored area"),
            _ => {}
        }
        drag.action = Some(action);
        drag.grabbed = (drag.target == Target::ToneCurve).then(|| {
            let mode = drag.curve_mode;
            curve_input_value(sample.curve_input, mode, sampled, sample.curve_top)
        });
        if drag.pointer == Pointer::Released {
            let drag = self.view.targeted.take().expect("checked above");
            if drag.travel != 0.
                && !action.is_empty()
                && *self.core.document.edit.recipe() == drag.start
            {
                let mut adjusted = drag.start.clone();
                action.apply(&drag.start, drag.travel * DRAG_RATE, &mut adjusted);
                if adjusted != drag.start {
                    let (name, value) = action.step(&adjusted);
                    self.change_edit(Some(Step::new(name, value)), |r| {
                        action.apply(&drag.start, drag.travel * DRAG_RATE, r);
                    });
                }
            }
        }
    }
    /// The sliders a drag is moving, for the panel to highlight.
    pub(in crate::app) fn targeted_weights(&self) -> Option<TargetWeights> {
        self.view
            .targeted
            .as_ref()
            .and_then(|d| d.weights())
            .copied()
    }
    /// A Tone Curve drag whose sample is in, for the panel to mark what it holds.
    pub(in crate::app) fn targeted_curve_grab(&self) -> Option<CurveGrab> {
        let d = self.view.targeted.as_ref()?;
        Some(CurveGrab {
            mode: d.curve_mode,
            input: d.grabbed?,
            action: d.action?,
        })
    }
}

/// The tool's button in a panel: a crosshair scope, lit while the tool is open.
/// Returns whether it was clicked.
pub(in crate::app) fn target_button(
    ui: &mut egui::Ui,
    rect: Rect,
    active: bool,
    tip: &str,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let response = ui
        .interact(rect, ui.id().with(("targeted", tip)), Sense::click())
        .on_hover_text(tip);
    let fill = if active {
        palette.tone(Tone::PRESSED)
    } else if response.hovered() {
        palette.tone(Tone::HOVER)
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
    }
    let ink = palette.tone(if active || response.hovered() {
        Tone::BRIGHT
    } else {
        Tone::SECONDARY
    });
    icons::paint_at(ui.painter(), Icon::Crosshair, rect.center(), 14., ink);
    response.clicked()
}

/// What the HSL target button adjusts for the Adjust tab `index` (0 Hue, 1
/// Saturation, 2 Luminance).
pub(in crate::app) fn hsl_target(index: usize) -> Target {
    Target::Hsl(HslChannel::ALL[index.min(2)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{CameraImage, Metadata};
    use crate::model::panels::{Panel, PanelState};
    use eframe::egui::Pos2;
    use std::sync::Arc;

    /// An editor showing a 200 × 200 photo: an orange left half, a gray right one.
    fn editor(ctx: &egui::Context) -> Editor {
        let mut editor = Editor::with_context(
            ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 200,
            height: 200,
            pixels: (0..40000)
                .map(|i| {
                    if i % 200 < 100 {
                        [0.5, 0.25, 0.08]
                    } else {
                        [0.2; 3]
                    }
                })
                .collect(),
            metadata: Metadata {
                width: 200,
                height: 200,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        editor.core.document.set_image(image);
        editor.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([200, 200], Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        editor
    }

    /// One frame of the photo, as an edit frame, with `events`.
    fn frame(ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.events(ui.ctx());
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Waits for the drag's sample, drawing frames with no input meanwhile.
    fn wait_for_sample(ctx: &egui::Context, editor: &mut Editor) {
        let start = std::time::Instant::now();
        while editor.core.document.targeted_pick.is_running() {
            assert!(start.elapsed().as_secs() < 60, "no sample");
            std::thread::sleep(std::time::Duration::from_millis(5));
            editor.events(ctx);
        }
    }

    #[test]
    fn a_drag_on_orange_raises_its_saturation_as_one_step() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::ColorMixer, PanelState::Off);
        e.toggle_targeted(Target::Hsl(HslChannel::Saturation));
        assert_eq!(
            e.view.tool(),
            Tool::Targeted(Target::Hsl(HslChannel::Saturation))
        );
        assert_eq!(e.view.mixer_adjust, 1);
        frame(&ctx, &mut e, vec![]);
        let at = Pos2::new(50., 100.);
        frame(
            &ctx,
            &mut e,
            vec![egui::Event::PointerMoved(at), button(at, true)],
        );
        // Past egui's drag threshold, the drag starts and samples the press point.
        let mut y = 100.;
        for _ in 0..3 {
            y -= 10.;
            frame(
                &ctx,
                &mut e,
                vec![egui::Event::PointerMoved(Pos2::new(50., y))],
            );
        }
        assert!(e.view.targeted.is_some());
        wait_for_sample(&ctx, &mut e);
        for _ in 0..2 {
            y -= 10.;
            frame(
                &ctx,
                &mut e,
                vec![egui::Event::PointerMoved(Pos2::new(50., y))],
            );
        }
        let weights = e.targeted_weights().expect("sampled");
        assert_eq!(weights.shares[1], 1., "orange leads: {:?}", weights.shares);
        let end = Pos2::new(50., y);
        frame(&ctx, &mut e, vec![button(end, false)]);
        frame(&ctx, &mut e, vec![]);
        let r = e.core.document.edit.recipe();
        // Dragged up 50 points from the press: orange saturation up by 50/250.
        let travelled = (100. - y) * DRAG_RATE;
        assert!(
            (r.hsl[1][1] - travelled).abs() < 0.05 && r.hsl[1][1] > 0.,
            "{:?}",
            r.hsl
        );
        assert!(r.hsl.iter().all(|b| b[0] == 0. && b[2] == 0.));
        assert_eq!(r.panels.state(Panel::ColorMixer), PanelState::On);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert_eq!(steps[0].name, "Orange Saturation");
        assert!(e.view.targeted.is_none());
        // The tool stays until Esc or its button puts it away.
        assert!(matches!(e.view.tool(), Tool::Targeted(_)));
        e.toggle_targeted(Target::Hsl(HslChannel::Saturation));
        assert_eq!(e.view.tool(), Tool::None);
    }

    /// Should the sample panic, it still reports, so the drag stops waiting.
    #[test]
    fn a_panicking_sample_still_reports_and_stops_running() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.core
            .document
            .set_image(crate::app::develop::one_shot_worker_tests::broken_photo());
        e.toggle_targeted(Target::ToneCurve);
        e.start_targeted_drag(Target::ToneCurve, [0.5, 0.5]);
        assert!(e.core.document.targeted_pick.is_running());
        let (sampled, result) = loop {
            match e.core.rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(crate::app::worker::Event::TargetedSample {
                    sampled, result, ..
                }) => break (sampled, result),
                Ok(_) => continue,
                Err(err) => panic!("no sample: {err}"),
            }
        };
        assert_eq!(*sampled, *e.core.document.edit.recipe());
        assert_eq!(
            result.as_ref().map(|_| ()),
            Err(&"Cannot sample the photo: sampling failed unexpectedly".to_string())
        );
        e.targeted_sample_ready(&sampled, result);
        assert!(!e.core.document.targeted_pick.is_running());
    }

    #[test]
    fn a_drag_released_before_its_sample_is_applied_when_it_arrives() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.view.parametric_curve = true;
        e.toggle_targeted(Target::ToneCurve);
        assert!(e.view.parametric_curve);
        let before = e.core.document.edit.recipe().clone();
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(25.));
        e.release_targeted();
        assert_eq!(*e.core.document.edit.recipe(), before);
        wait_for_sample(&ctx, &mut e);
        let r = e.core.document.edit.recipe();
        let moved: Vec<usize> = (0..4).filter(|i| r.effects.parametric[*i] != 0.).collect();
        assert_eq!(moved.len(), 1, "{:?}", r.effects.parametric);
        assert!((r.effects.parametric[moved[0]] - 0.1).abs() < 1e-6);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert!(steps[0].name.starts_with("Region "), "{}", steps[0].name);
        e.undo();
        assert_eq!(*e.core.document.edit.recipe(), before);
    }

    #[test]
    fn travel_before_the_sample_lands_when_released_without_moving_again() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.view.parametric_curve = true;
        e.toggle_targeted(Target::ToneCurve);
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(25.));
        // The sample arrives while the button is still down; then it is released.
        wait_for_sample(&ctx, &mut e);
        assert!(e.view.targeted.is_some());
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(0.));
        e.release_targeted();
        assert!(
            (e.core
                .document
                .edit
                .recipe()
                .effects
                .parametric
                .iter()
                .sum::<f32>()
                - 0.1)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn a_sample_is_dropped_when_the_edit_changed_meanwhile() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.toggle_targeted(Target::ToneCurve);
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        e.core.document.edit.setup_mut().exposure = 0.7;
        wait_for_sample(&ctx, &mut e);
        assert!(e.view.targeted.is_none());
        // Or after it arrived, while the drag goes on.
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        wait_for_sample(&ctx, &mut e);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(10.));
        e.core.document.edit.setup_mut().exposure = 0.2;
        let changed = e.core.document.edit.recipe().clone();
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(10.));
        assert!(e.view.targeted.is_none());
        assert_eq!(*e.core.document.edit.recipe(), changed);
    }

    #[test]
    fn neutral_colors_move_nothing_and_the_tool_follows_the_treatment() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        let before = e.core.document.edit.recipe().clone();
        e.toggle_targeted(Target::Hsl(HslChannel::Hue));
        e.start_targeted_drag(Target::Hsl(HslChannel::Hue), [0.75, 0.5]);
        wait_for_sample(&ctx, &mut e);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(40.));
        assert_eq!(*e.core.document.edit.recipe(), before);
        assert!(
            e.core.messages.line().contains("Nothing to adjust"),
            "{}",
            e.core.messages.line()
        );
        // B&W's tool is for black & white photos only; converting puts the Color
        // Mixer's away.
        e.toggle_targeted(Target::BlackWhite);
        assert!(matches!(e.view.tool(), Tool::Targeted(Target::Hsl(_))));
        e.core.document.edit.setup_mut().effects.monochrome = true;
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);
        assert!(e.view.targeted.is_none());
        e.toggle_targeted(Target::BlackWhite);
        assert_eq!(e.view.tool(), Tool::Targeted(Target::BlackWhite));
        // Switching between Parametric and Point curves keeps the Tone Curve
        // targeted tool open; another target drops a drag still waiting for its sample.
        e.core.document.edit.setup_mut().effects.monochrome = false;
        e.view.parametric_curve = true;
        e.toggle_targeted(Target::ToneCurve);
        e.view.parametric_curve = false;
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::ToneCurve));
        e.toggle_targeted(Target::Hsl(HslChannel::Hue));
        e.view.mixer_adjust = 3;
        e.start_targeted_drag(Target::Hsl(HslChannel::Hue), [0.25, 0.5]);
        e.toggle_targeted(Target::Hsl(HslChannel::Saturation));
        e.keep_targeted_tool();
        assert!(e.view.targeted.is_none());
    }

    #[test]
    fn bw_shortcut_opens_its_tool_on_a_monochrome_photo_and_esc_puts_it_away() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        let press = |e: &mut Editor, key: egui::Key, modifiers: egui::Modifiers| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                        .chain([true, false].map(|pressed| egui::Event::Key {
                            key,
                            physical_key: Some(key),
                            pressed,
                            repeat: false,
                            modifiers,
                        }))
                        .collect(),
                    ..Default::default()
                },
                |ui| e.develop_shortcuts(ui.ctx()),
            );
            output.textures_delta.clear();
        };
        // The keymap pins cover the other tools' shortcuts and a color photo.
        let all = egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        e.core.document.edit.setup_mut().effects.monochrome = true;
        press(&mut e, egui::Key::G, all);
        assert_eq!(e.view.tool(), Tool::Targeted(Target::BlackWhite));
        press(&mut e, egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(e.view.tool(), Tool::None);
    }

    /// The Tone Curve marks what a drag took hold of for the whole drag: the
    /// pixel it started on, not the one the pointer has since moved over.
    #[test]
    fn a_tone_curve_drag_holds_the_tone_it_started_on() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.view.parametric_curve = true;
        e.toggle_targeted(Target::ToneCurve);
        let grabbed_at = |e: &mut Editor, at: [f32; 2]| {
            e.start_targeted_drag(Target::ToneCurve, at);
            wait_for_sample(&ctx, e);
            e.targeted_curve_grab().expect("the sample is in")
        };
        let left = grabbed_at(&mut e, [0.25, 0.5]).input;
        e.release_targeted();
        let grab = grabbed_at(&mut e, [0.75, 0.5]);
        assert_eq!(grab.mode, CurveMode::Parametric);
        assert!((grab.input - left).abs() > 0.05, "{} {left}", grab.input);
        // The pointer moves over the other half as the drag goes on.
        e.view.readout.at = Some([0.25, 0.5]);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(-25.));
        assert_eq!(e.targeted_curve_grab().map(|g| g.input), Some(grab.input));
        e.release_targeted();
        assert_eq!(e.targeted_curve_grab(), None);
    }

    /// A full point curve with no point near the photo's tone says so and moves
    /// nothing, not the point nearest where a new one would go.
    #[test]
    fn a_full_point_curve_moves_nothing_far_from_its_points() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        e.core.document.edit.setup_mut().curve.points = (0..MAX_POINTS - 1)
            .map(|i| i as f32 / 255.)
            .chain([1.])
            .map(|x| [x, x])
            .collect();
        let before = e.core.document.edit.recipe().clone();
        e.toggle_targeted(Target::ToneCurve);
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        wait_for_sample(&ctx, &mut e);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(-40.));
        e.release_targeted();
        assert_eq!(*e.core.document.edit.recipe(), before);
        assert!(
            e.core.messages.line().contains("already has 32 points"),
            "{}",
            e.core.messages.line()
        );
    }

    #[test]
    fn targeted_tone_curve_keeps_point_curve_and_edits_active_channel() {
        let ctx = egui::Context::default();
        let mut e = editor(&ctx);
        // Point curve (RGB) is open by default; clicking TAT must not switch to Parametric.
        assert!(!e.view.parametric_curve);
        assert_eq!(e.view.selected_curve, 0);
        e.toggle_targeted(Target::ToneCurve);
        assert!(!e.view.parametric_curve);
        assert_eq!(e.view.tool(), Tool::Targeted(Target::ToneCurve));

        // Drag up on the gray right half: adds a point on the RGB curve and lifts it.
        let before = e.core.document.edit.recipe().clone();
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        wait_for_sample(&ctx, &mut e);
        assert!(
            e.targeted_curve_grab()
                .and_then(|g| g.action.point_curve())
                .is_some()
        );
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(25.));
        e.release_targeted();

        let r = e.core.document.edit.recipe().clone();
        assert_eq!(r.curve.points.len(), 3, "{:?}", r.curve.points);
        let added = r.curve.points[1];
        assert!(added[1] > added[0] + 0.08, "point lifted: {added:?}");
        assert_eq!(r.effects.parametric, [0.; 4]);
        assert_eq!(r.effects.channels, before.effects.channels);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert_eq!(steps[0].name, "Point Curve");
        assert!(steps[0].value.starts_with("RGB "), "{}", steps[0].value);

        // Dragging again at the same spot moves that existing point rather than adding another.
        e.start_targeted_drag(Target::ToneCurve, [0.75, 0.5]);
        wait_for_sample(&ctx, &mut e);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(-25.));
        e.release_targeted();
        let r2 = e.core.document.edit.recipe();
        assert_eq!(r2.curve.points.len(), 3, "{:?}", r2.curve.points);
        assert!(
            (r2.curve.points[1][1] - added[0]).abs() < 2. / 255.,
            "{:?} vs {:?}",
            r2.curve.points[1],
            added
        );

        // Switching to the Red channel keeps TAT active and edits only the Red curve.
        e.view.selected_curve = 1;
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::ToneCurve));
        let rgb_before = e.core.document.edit.recipe().curve.clone();
        e.start_targeted_drag(Target::ToneCurve, [0.25, 0.5]);
        wait_for_sample(&ctx, &mut e);
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.drag_targeted(25.));
        e.release_targeted();
        let r3 = e.core.document.edit.recipe();
        assert_eq!(r3.curve, rgb_before);
        assert_eq!(r3.effects.channels[0].points.len(), 3);
        assert_eq!(r3.effects.channels[1].points.len(), 2);
        assert_eq!(r3.effects.channels[2].points.len(), 2);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 3);
        assert!(steps[2].value.starts_with("Red "), "{}", steps[2].value);
    }

    #[test]
    fn leaving_category_or_opening_presets_ends_targeted_tool() {
        use crate::model::panels::EditCategory;

        let ctx = egui::Context::default();
        let mut e = editor(&ctx);

        // Activating HSL TAT switches to Color and stays active there.
        assert_eq!(e.core.panels.edit_category, EditCategory::Basic);
        e.toggle_targeted(Target::Hsl(HslChannel::Hue));
        assert_eq!(e.core.panels.edit_category, EditCategory::Color);
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::Hsl(HslChannel::Hue)));

        // Switching to another Edit category ends the targeted tool and any drag.
        e.start_targeted_drag(Target::Hsl(HslChannel::Hue), [0.25, 0.5]);
        e.show_develop_edit_category(EditCategory::Detail);
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);
        assert!(e.view.targeted.is_none());

        // Opening Presets / Looks / History also ends an active targeted tool.
        e.toggle_targeted(Target::Hsl(HslChannel::Saturation));
        assert_eq!(e.core.panels.edit_category, EditCategory::Color);
        assert!(e.open_develop_tabs());
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);

        // Activating Tone Curve TAT while Presets is open folds Presets, switches
        // to Basic, and stays active until leaving Basic.
        e.toggle_targeted(Target::ToneCurve);
        assert_eq!(e.core.panels.edit_category, EditCategory::Basic);
        assert!(
            !e.core
                .panels
                .of(Module::Develop)
                .shown(crate::app::shell::panels::WorkspacePanel::Presets)
        );
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::ToneCurve));

        e.show_develop_edit_category(EditCategory::Color);
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);
    }

    #[test]
    fn toggle_targeted_unfolds_adjustments_and_preserves_hidden_tab_restore_and_fullscreen() {
        use crate::app::shell::panels::{PanelChange, WorkspacePanel};
        use crate::model::panels::EditCategory;

        let ctx = egui::Context::default();
        let mut e = editor(&ctx);

        // 1. Folded Adjustments + open Presets on a visible right panel:
        //    activating TAT folds Presets and unfolds Adjustments so the
        //    targeted sliders show instead of collapsing to the bare rail.
        assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments)));
        assert!(!e.panel_shown(WorkspacePanel::Adjustments));
        assert!(e.open_develop_tabs());
        e.toggle_targeted(Target::Hsl(HslChannel::Hue));
        assert_eq!(e.core.panels.edit_category, EditCategory::Color);
        assert!(e.panel_shown(WorkspacePanel::Adjustments));
        assert!(!e.panel_shown(WorkspacePanel::Presets));
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::Hsl(HslChannel::Hue)));
        e.toggle_targeted(Target::Hsl(HslChannel::Hue));
        assert_eq!(e.view.tool(), Tool::None);

        // 2. Tab-hidden right panel with Left hidden and Presets open:
        //    activating TAT keeps panels hidden and preserves Tab restore;
        //    pressing Tab back restores Left hidden + Presets open and ends TAT.
        assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Left)));
        assert!(e.open_develop_tabs());
        assert!(e.change_panels(PanelChange::Sides));
        assert!(!e.panel_shown(WorkspacePanel::Right));
        assert!(e.core.tabbed.is_some());
        e.toggle_targeted(Target::ToneCurve);
        assert!(!e.panel_shown(WorkspacePanel::Right));
        assert!(e.core.tabbed.is_some());
        assert!(
            e.core
                .panels
                .of(Module::Develop)
                .shown(WorkspacePanel::Presets)
        );
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::Targeted(Target::ToneCurve));
        assert!(e.change_panels(PanelChange::Sides));
        assert!(!e.panel_shown(WorkspacePanel::Left));
        assert!(e.panel_shown(WorkspacePanel::Right));
        assert!(e.panel_shown(WorkspacePanel::Presets));
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);

        // 3. Whole-window mode (F) with Presets open:
        //    activating TAT stays in whole-window mode without mutating
        //    Presets; leaving F reveals Presets and ends TAT.
        let hidden = e.core.chrome.toggle(Module::Develop, false);
        e.chrome_view(hidden);
        assert!(e.core.chrome.hidden(Module::Develop));
        e.toggle_targeted(Target::Hsl(HslChannel::Saturation));
        assert!(e.core.chrome.hidden(Module::Develop));
        assert!(
            e.core
                .panels
                .of(Module::Develop)
                .shown(WorkspacePanel::Presets)
        );
        e.keep_targeted_tool();
        assert_eq!(
            e.view.tool(),
            Tool::Targeted(Target::Hsl(HslChannel::Saturation))
        );
        let shown = e.core.chrome.show();
        e.chrome_view(shown);
        e.keep_targeted_tool();
        assert_eq!(e.view.tool(), Tool::None);
    }
}
