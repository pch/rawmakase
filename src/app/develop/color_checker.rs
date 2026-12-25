//! Profile → ColorChecker…: looks for a ColorChecker Classic in the open photo off the
//! UI thread (`color_checker::measure`) and shows what it measured
//! before anything changes. **Use** puts the profile and white balance in the edit as
//! one History step; **Save Profile** imports the profile into the library.
use super::camera_thumbnail::upload;
use crate::app::library::Module;
use crate::app::ui::design::{self, Tone, button, inset, radius, space, text};
use crate::app::ui::widgets::{modal_frame, name_dialog, primary_button};
use crate::app::{Editor, history::Step, ui::theme, worker::Event};
use crate::color_checker::{Measured, apply, measure};
use crate::import::ImportKind;
use crate::model::recipe::Recipe;
use crate::storage::Identity;
use eframe::egui::{self, Color32, Stroke, Vec2};
use rawmakase_cancel::Cancel;
use std::{path::PathBuf, sync::Arc};

const TITLE: &str = "ColorChecker";
const CHANGED: &str = "The photo's file changed since it was opened; open the photo again";
/// The box each picture fits in.
const PICTURE: Vec2 = Vec2::new(360., 400.);

/// The window, and the last profile saved from it.
#[derive(Default)]
pub(in crate::app) struct ColorChecker {
    open: Option<Window>,
    /// Holds the DCP's temporary folder while the import reads it, also once the
    /// window is closed.
    saving: Option<Arc<tempfile::TempDir>>,
}
struct Window {
    /// The photo it was opened for ([`Document::load_id`]).
    ///
    /// [`Document::load_id`]: crate::app::develop::document::Document::load_id
    load: u64,
    /// The edit the comparison is made of.
    recipe: Recipe,
    shown: Shown,
}
/// The two pictures, converted for a monitor's profile.
type Textures = (Option<PathBuf>, [egui::TextureHandle; 2]);
enum Shown {
    Looking,
    Failed(String),
    Found(Box<Measured>, Option<Textures>),
}
#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Close,
    Save,
    Use,
}

impl Editor {
    /// Whether Profile → ColorChecker… can run: a color RAW, opened from its original.
    pub(in crate::app) fn can_measure_color_checker(&self) -> bool {
        self.camera_look_unavailable().is_none()
            && self.core.document.path.is_some()
            && self
                .core
                .document
                .metadata
                .as_ref()
                .is_some_and(|m| !m.is_rendered() && !m.monochrome)
    }
    pub(in crate::app) fn color_checker_open(&self) -> bool {
        self.color_checker.open.is_some()
    }
    /// Opens the window and looks for the chart; it arrives as [`Event::ColorChecker`].
    pub(in crate::app) fn start_color_checker(&mut self) {
        let Some(path) = self
            .core
            .document
            .path
            .clone()
            .filter(|_| self.can_measure_color_checker())
        else {
            return;
        };
        if self.core.document.auto.is_running()
            || self.core.document.straighten.is_running()
            || self.core.document.camera_look.is_running()
        {
            self.core
                .messages
                .warn("The photo's edit is still being worked out; open ColorChecker again when it is done");
            return;
        }
        let (generation, cancel) = self.core.document.color_checker.start();
        let id = self.core.document.load_id();
        let recipe = self.core.document.edit.recipe().clone();
        self.color_checker.open = Some(Window {
            load: id,
            recipe: recipe.clone(),
            shown: Shown::Looking,
        });
        let opened = self.core.document.file.clone();
        let lenses = self.core.libraries.lenses.clone();
        let send = move |tx: &std::sync::mpsc::Sender<Event>, result| {
            let _ = tx.send(Event::ColorChecker {
                id,
                generation,
                result,
            });
        };
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                // The photo shown, not a file that replaced it on disk.
                let same = || opened.is_some() && Identity::read(&path).ok() == opened;
                let result = tempfile::tempdir().map_err(Into::into).and_then(|staging| {
                    anyhow::ensure!(same(), CHANGED);
                    let found = measure(&path, &lenses, &recipe, staging, Cancel::new(&cancel))?;
                    anyhow::ensure!(same(), CHANGED);
                    Ok(found)
                });
                send(tx, result.map(Box::new).map_err(|e| format!("{e:#}")));
            },
            move |tx, message| send(tx, Err(message)),
        );
    }
    /// What the search found, unless the window was closed or asked again meanwhile.
    pub(in crate::app) fn color_checker_ready(
        &mut self,
        generation: u64,
        result: Result<Box<Measured>, String>,
    ) {
        if generation != self.core.document.color_checker.id() {
            return;
        }
        self.core.document.color_checker.finish(generation);
        if let Some(window) = &mut self.color_checker.open {
            window.shown = match result {
                Ok(found) => Shown::Found(found, None),
                Err(why) => Shown::Failed(why),
            };
        }
    }
    fn close_color_checker(&mut self) {
        self.color_checker.open = None;
        self.core.document.color_checker.invalidate();
    }
    /// The window, while open. It closes with the photo it was opened for and on
    /// leaving Develop, and offers nothing once the edit it compares has changed.
    pub(in crate::app) fn color_checker_window(&mut self, ctx: &egui::Context) {
        let Some(window) = &self.color_checker.open else {
            return;
        };
        if window.load != self.core.document.load_id() || self.core.module != Module::Develop {
            self.close_color_checker();
            return;
        }
        if !matches!(window.shown, Shown::Failed(_))
            && window.recipe != *self.core.document.edit.recipe()
        {
            self.core.document.color_checker.invalidate();
            if let Some(window) = &mut self.color_checker.open {
                window.shown =
                    Shown::Failed("The photo's edit changed; open ColorChecker again".into());
            }
        }
        match self.color_checker_ui(ctx) {
            None => {}
            Some(Choice::Close) => self.close_color_checker(),
            Some(Choice::Save) => self.save_color_checker(ctx),
            Some(Choice::Use) => self.use_color_checker(),
        }
    }
    fn save_color_checker(&mut self, ctx: &egui::Context) {
        if let Some(Window {
            shown: Shown::Found(found, _),
            ..
        }) = &self.color_checker.open
        {
            // An import under way still reads the folder held for it.
            if self.core.importing.is_some() {
                return;
            }
            self.color_checker.saving = Some(found.staging.clone());
            let file = found.dcp.clone();
            self.import(ImportKind::CameraProfiles, vec![file], ctx);
        }
    }
    fn use_color_checker(&mut self) {
        let window = self.color_checker.open.take();
        let (Some(Shown::Found(found, _)), Some(m)) =
            (window.map(|w| w.shown), self.core.document.metadata.clone())
        else {
            return;
        };
        self.change_edit(Some(Step::new(TITLE, "")), |r| {
            apply(r, found.profile.clone(), found.gains, &m)
        });
        self.core
            .messages
            .done(format!("{} applied", found.profile.name));
    }
    fn color_checker_ui(&mut self, ctx: &egui::Context) -> Option<Choice> {
        let palette = theme::palette(ctx);
        let monitor = self.view.display_profile();
        let saving = self.core.importing.is_some();
        let window = self.color_checker.open.as_mut()?;
        let saved = matches!(&window.shown, Shown::Found(found, _)
            if self.core.document.profiles.contains(&found.profile));
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::new("color-checker"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                name_dialog(ui, TITLE);
                let found = matches!(window.shown, Shown::Found(..));
                ui.set_width(if found {
                    2. * PICTURE.x + space::L
                } else {
                    400.
                });
                ui.label(
                    egui::RichText::new(TITLE)
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::S);
                match &mut window.shown {
                    Shown::Looking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking for a ColorChecker Classic in this photo…");
                        });
                    }
                    Shown::Failed(why) => {
                        ui.label(why.as_str());
                    }
                    Shown::Found(found, textures) => {
                        if textures.as_ref().is_some_and(|(on, _)| *on != monitor) {
                            *textures = None;
                        }
                        let (_, [before, after]) = textures.get_or_insert_with(|| {
                            let pictures = [&found.before, &found.after]
                                .map(|picture| upload(ctx, picture, monitor.as_deref()));
                            (monitor.clone(), pictures)
                        });
                        let detail = |text: String| {
                            egui::RichText::new(text)
                                .size(text::SMALL)
                                .color(palette.tone(Tone::SECONDARY))
                        };
                        ui.label(detail(
                            "The profile and white balance suit photos taken in the same light. \
                             Check the whole photo: where another light reaches it, its colors \
                             will be off."
                                .into(),
                        ));
                        ui.add_space(space::L);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = space::L;
                            let grid = Some(found.patches.as_slice());
                            for (picture, grid, name) in [
                                (&*before, grid, "Now"),
                                (&*after, None, "With this profile and white balance"),
                            ] {
                                ui.vertical(|ui| {
                                    ui.set_width(PICTURE.x);
                                    ui.label(name);
                                    ui.add_space(space::XS);
                                    draw(ui, picture, grid, name);
                                });
                            }
                        });
                        ui.add_space(space::L);
                        if window.recipe.has_active_filters() {
                            ui.label(detail(
                                "Both pictures leave out the edit's extension filters.".into(),
                            ));
                        }
                        ui.label(format!(
                            "Average color error on the chart (ΔE00): {:.1} with RAWmakase \
                             Standard as shot, {:.1} with this profile and white balance",
                            found.error_before, found.error_after
                        ));
                        ui.label(detail(match saved {
                            true => format!("Saved as {}", found.profile.name),
                            false => format!(
                                "{}. Save it to have it in the Profile menu and in sidecars; \
                                 Copy and Sync carry it either way.",
                                found.profile.name
                            ),
                        }));
                    }
                }
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if found {
                            if primary_button(ui, "Use").clicked() {
                                choice = Some(Choice::Use);
                            }
                            let save =
                                egui::Button::new(if saved { "Saved" } else { "Save Profile" });
                            if ui.add_enabled(!saved && !saving, save).clicked() {
                                choice = Some(Choice::Save);
                            }
                        }
                        let close = match window.shown {
                            Shown::Failed(_) => "Close",
                            _ if saved => "Close",
                            _ => "Cancel",
                        };
                        if ui.button(close).clicked() {
                            choice = Some(Choice::Close);
                        }
                    });
                });
            });
        if response.should_close() && choice.is_none() {
            choice = Some(Choice::Close);
        }
        choice
    }
}

/// `picture` fitted to [`PICTURE`], with the measured areas outlined on it.
fn draw(
    ui: &mut egui::Ui,
    picture: &egui::TextureHandle,
    patches: Option<&[[[f32; 2]; 4]]>,
    name: &str,
) {
    let size = picture.size_vec2();
    let size = size * (PICTURE.x / size.x).min(PICTURE.y / size.y);
    let image = egui::Image::new((picture.id(), size))
        .corner_radius(radius::CONTROL)
        .alt_text(name);
    let rect = ui.add(image).rect;
    for quad in patches.into_iter().flatten() {
        let points = quad
            .map(|[x, y]| rect.lerp_inside(Vec2::new(x, y)))
            .to_vec();
        let outline =
            |width, color| egui::Shape::closed_line(points.clone(), Stroke::new(width, color));
        ui.painter()
            .add(outline(2.5, Color32::from_black_alpha(160)));
        ui.painter().add(outline(1., Color32::WHITE));
    }
}

#[cfg(test)]
#[path = "color_checker_editor_tests.rs"]
mod editor_tests;
