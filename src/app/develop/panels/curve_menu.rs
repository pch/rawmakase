//! The Tone Curve panel's Point Curve menu: Lightroom's Linear, Medium Contrast and
//! Strong Contrast, the curves saved here, and Save… to save the photo's whole point
//! curve under a name. Choosing a curve is one History step.
use crate::app::ui::design::{self, Tone, button, inset, space, text};
use crate::app::ui::widgets::{modal_frame, primary_button};
use crate::app::{Editor, ui::theme};
use crate::model::panels::{Panel, PanelState};
use crate::presets::curves::{BuiltinCurve, PointCurve, SavedCurve, SavedCurves};
use eframe::egui::{self, Color32};

/// The saved curves, read once when the menu is first shown, and the name being
/// typed in the Save Point Curve window while it is open.
#[derive(Default)]
pub(in crate::app) struct CurveMenu {
    saved: Option<Vec<SavedCurve>>,
    saving: Option<CurveSave>,
}

impl CurveMenu {
    /// Clears any in-flight Save Point Curve modal when switching or closing photos,
    /// keeping the cached list of saved curve presets.
    pub(in crate::app) fn clear_document(&mut self) {
        self.saving = None;
    }
}

/// Which point curve the Point Curve menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CurveTarget {
    /// The Tone Curve panel's global point curve.
    Global,
    /// A mask's local point curve, resolved by its session [`MaskId`](crate::model::masks::MaskId).
    Mask(crate::model::masks::MaskId),
}

/// The Save Point Curve window's name field, which takes the keyboard once.
struct CurveSave {
    name: String,
    focused: bool,
    target: CurveTarget,
}

/// What was chosen in the menu.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum CurveChoice {
    Builtin(CurveTarget, BuiltinCurve),
    Saved(CurveTarget, SavedCurve),
    Save(CurveTarget),
}

/// What the Save Point Curve window asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveChoice {
    Save,
    Cancel,
}

impl Editor {
    /// The saved curves, read from the Curves folder the first time.
    pub(in crate::app) fn saved_curves(&mut self) -> Vec<SavedCurve> {
        if self.curves.saved.is_none() {
            self.reload_saved_curves(&SavedCurves::in_data_dir(&crate::environment::data_dir()));
        }
        self.curves.saved.clone().unwrap_or_default()
    }
    fn reload_saved_curves(&mut self, store: &SavedCurves) {
        let list = store.list();
        if let Some(error) = list.errors.first() {
            self.core
                .messages
                .fail(format!("Point curve not read: {error}"));
        }
        self.curves.saved = Some(list.curves);
    }
    /// Carries out a choice from the Point Curve menu as one History step.
    pub(in crate::app) fn choose_point_curve(&mut self, choice: CurveChoice) {
        let mut draft = self.core.document.edit.recipe().clone();
        let (step_name, value) = match choice {
            CurveChoice::Builtin(CurveTarget::Global, curve) => {
                curve.apply(&mut draft);
                draft.panels.set(Panel::ToneCurve, PanelState::On);
                ("Point Curve".to_string(), curve.name().to_string())
            }
            CurveChoice::Saved(CurveTarget::Global, saved) => {
                saved.curve.apply(&mut draft);
                draft.panels.set(Panel::ToneCurve, PanelState::On);
                ("Point Curve".to_string(), saved.name)
            }
            CurveChoice::Builtin(CurveTarget::Mask(id), curve) => {
                let Some(index) = self.core.document.edit.mask_index(id) else {
                    return;
                };
                draft.masks[index].curves.master = curve.curve();
                draft.panels.set(Panel::Masks, PanelState::On);
                let mask_name = crate::model::masks::display_name(&draft.masks, index);
                (
                    format!("{mask_name}: Point Curve"),
                    curve.name().to_string(),
                )
            }
            CurveChoice::Saved(CurveTarget::Mask(id), saved) => {
                let Some(index) = self.core.document.edit.mask_index(id) else {
                    return;
                };
                // A mask's curves end at white.
                let curves = &mut draft.masks[index].curves;
                curves.master = saved.curve.rgb.cut_at_white();
                curves.channels = saved.curve.channels.each_ref().map(|c| c.cut_at_white());
                draft.panels.set(Panel::Masks, PanelState::On);
                let mask_name = crate::model::masks::display_name(&draft.masks, index);
                (format!("{mask_name}: Point Curve"), saved.name)
            }
            CurveChoice::Save(target) => {
                self.curves.saving = Some(CurveSave {
                    name: String::new(),
                    focused: false,
                    target,
                });
                return;
            }
        };
        if draft != *self.core.document.edit.recipe() {
            self.change_edit(
                Some(crate::app::history::Step::new(step_name, value)),
                |r| *r = draft,
            );
        }
    }
    /// Whether the Save Point Curve window is open.
    pub(in crate::app) fn curve_save_open(&self) -> bool {
        self.curves.saving.is_some()
    }
    /// The Save Point Curve window, while open.
    pub(in crate::app) fn curve_save_window(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        let Some(saving) = &mut self.curves.saving else {
            return;
        };
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::new("save-point-curve"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, "Save Point Curve");
                ui.set_width(380.);
                ui.label(
                    egui::RichText::new("Save Point Curve")
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::S);
                ui.label(
                    egui::RichText::new(
                        "Saves the RGB, Red, Green and Blue curves for the Point Curve menu.",
                    )
                    .size(text::SMALL)
                    .color(palette.tone(Tone::SECONDARY)),
                );
                ui.add_space(space::L);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut saving.name)
                        .hint_text("Curve name")
                        .desired_width(f32::INFINITY),
                );
                if !saving.focused {
                    field.request_focus();
                    saving.focused = true;
                }
                let named = !saving.name.trim().is_empty();
                if named && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    choice = Some(SaveChoice::Save);
                }
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(named, |ui| primary_button(ui, "Save"))
                            .inner
                            .clicked()
                        {
                            choice = Some(SaveChoice::Save);
                        }
                        if ui.button("Cancel").clicked() {
                            choice = Some(SaveChoice::Cancel);
                        }
                    });
                });
            });
        if response.should_close() {
            choice = Some(SaveChoice::Cancel);
        }
        let Some(choice) = choice else {
            return;
        };
        let saving = self.curves.saving.take().expect("open above");
        if choice == SaveChoice::Save {
            self.save_point_curve(
                &SavedCurves::in_data_dir(&crate::environment::data_dir()),
                &saving.name,
                saving.target,
            );
        }
    }
    /// Saves the target's point curve as `name` in `store`, and lists it.
    fn save_point_curve(&mut self, store: &SavedCurves, name: &str, target: CurveTarget) {
        let curve = match target {
            CurveTarget::Global => PointCurve::of(self.core.document.edit.recipe()),
            CurveTarget::Mask(id) => {
                let Some(index) = self.core.document.edit.mask_index(id) else {
                    self.core
                        .messages
                        .fail("Point curve not saved: mask no longer exists");
                    return;
                };
                let mask = &self.core.document.edit.recipe().masks[index];
                PointCurve {
                    rgb: mask.curves.master.clone(),
                    channels: mask.curves.channels.clone(),
                }
            }
        };
        match store.save(name, &curve) {
            Ok(_) => {
                let saved = format!("Point curve {} saved", name.trim());
                self.core.messages.clear_line();
                self.reload_saved_curves(store);
                // A curve the reload could not read is said too.
                if self.core.messages.line().is_empty() {
                    self.core.messages.done(saved);
                } else {
                    // The curve not read has its own card.
                    let line = format!("{saved}. {}", self.core.messages.line());
                    self.core.messages.note(line);
                }
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Point curve not saved: {e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_a_curve_is_one_named_history_step_that_turns_the_panel_on() {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::ToneCurve, PanelState::Off);
        let before = e.core.document.edit.recipe().clone();
        e.choose_point_curve(CurveChoice::Builtin(
            CurveTarget::Global,
            BuiltinCurve::MediumContrast,
        ));
        let r = e.core.document.edit.recipe();
        assert_eq!(r.curve, BuiltinCurve::MediumContrast.curve());
        assert_eq!(r.panels.state(Panel::ToneCurve), PanelState::On);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert_eq!(
            (steps[0].name.as_str(), steps[0].value.as_str()),
            ("Point Curve", "Medium Contrast")
        );
        e.undo();
        assert_eq!(*e.core.document.edit.recipe(), before);

        // The same curve again, with the panel off: it turns on, as one step.
        e.core.document.edit.setup_mut().curve = BuiltinCurve::MediumContrast.curve();
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::ToneCurve, PanelState::Off);
        e.choose_point_curve(CurveChoice::Builtin(
            CurveTarget::Global,
            BuiltinCurve::MediumContrast,
        ));
        let r = e.core.document.edit.recipe();
        assert_eq!(r.panels.state(Panel::ToneCurve), PanelState::On);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!((applied, steps[0].name.as_str()), (1, "Point Curve"));
        // Once more, with nothing to change: no step, and the next edit keeps its
        // own name.
        e.choose_point_curve(CurveChoice::Builtin(
            CurveTarget::Global,
            BuiltinCurve::MediumContrast,
        ));
        assert_eq!(e.core.document.edit.history().steps().1, 1);
        e.change_edit(None, |r| r.exposure = 0.5);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 2);
        assert_ne!(steps[1].name, "Point Curve");
    }

    #[test]
    fn a_saved_curve_is_listed_and_loads_all_four_curves_in_one_step() {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let d = tempfile::tempdir().unwrap();
        let store = SavedCurves {
            dir: d.path().join("Curves"),
        };
        e.curves.saved = Some(Vec::new());
        e.core.document.edit.setup_mut().curve = BuiltinCurve::StrongContrast.curve();
        // Points on Lightroom's 0–255 steps, as saved curves keep them.
        e.core.document.edit.setup_mut().effects.channels[1].points =
            vec![[0., 0.], [128. / 255., 153. / 255.], [1., 1.]];
        let saved_recipe = e.core.document.edit.recipe().clone();
        e.save_point_curve(&store, "Green Lift", CurveTarget::Global);
        assert_eq!(e.core.messages.line(), "Point curve Green Lift saved");
        let saved = e.saved_curves();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Green Lift");
        // A curve file that can't be read is still said after a save.
        std::fs::write(store.dir.join("Broken.xmp"), "<not xmp").unwrap();
        e.save_point_curve(&store, "Other", CurveTarget::Global);
        assert!(
            e.core
                .messages
                .line()
                .starts_with("Point curve Other saved"),
            "{}",
            e.core.messages.line()
        );
        assert!(
            e.core.messages.line().contains("Broken.xmp"),
            "{}",
            e.core.messages.line()
        );
        std::fs::remove_file(store.dir.join("Broken.xmp")).unwrap();
        // Saving again under the same name keeps the first.
        e.save_point_curve(&store, "Green Lift", CurveTarget::Global);
        assert!(
            e.core.messages.line().contains("already saved"),
            "{}",
            e.core.messages.line()
        );

        e.core
            .document
            .edit
            .replace(crate::model::recipe::Recipe::default());
        e.choose_point_curve(CurveChoice::Saved(CurveTarget::Global, saved[0].clone()));
        let r = e.core.document.edit.recipe();
        assert_eq!(r.curve, saved_recipe.curve);
        assert_eq!(r.effects.channels, saved_recipe.effects.channels);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert_eq!(steps[0].value, "Green Lift");
        assert_eq!(crate::presets::curves::shown_name(r, &saved), "Green Lift");
    }

    #[test]
    fn mask_point_curve_menu_turns_on_masks_not_tone_curve_and_preserves_refine_saturation() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::ToneCurve, PanelState::Off);
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::Masks, PanelState::Off);
        let mut mask = MaskGroup {
            name: "Sky".into(),
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })],
            ..Default::default()
        };
        mask.curves.refine_saturation = 0.4;
        e.core.document.edit.setup_mut().masks.push(mask);
        let id = e.core.document.edit.mask_id(0).unwrap();

        e.choose_point_curve(CurveChoice::Builtin(
            CurveTarget::Mask(id),
            BuiltinCurve::MediumContrast,
        ));
        let r = e.core.document.edit.recipe();
        assert_eq!(r.panels.state(Panel::Masks), PanelState::On);
        assert_eq!(r.panels.state(Panel::ToneCurve), PanelState::Off);
        assert_eq!(
            r.masks[0].curves.master,
            BuiltinCurve::MediumContrast.curve()
        );
        assert_eq!(r.masks[0].curves.refine_saturation, 0.4);
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 1);
        assert_eq!(
            (steps[0].name.as_str(), steps[0].value.as_str()),
            ("Sky: Point Curve", "Medium Contrast")
        );

        // Save dialog closes on close_document.
        e.choose_point_curve(CurveChoice::Save(CurveTarget::Mask(id)));
        assert!(e.curve_save_open());
        e.close_document();
        assert!(!e.curve_save_open());
    }
}
