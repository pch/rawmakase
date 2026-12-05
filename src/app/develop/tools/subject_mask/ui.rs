//! The Masking drawer's side of the extensions' mask generators, Subject, Sky
//! and Background among them: their tiles, what they are waiting for, and
//! what went wrong. Everything stays in the drawer; a selection that fails or
//! is cancelled leaves the photo as it was. The bundled AI masks' tiles keep
//! the icons, order and wording Select Subject always had.
use super::{Failed, Failure, Feature, Prompt, Request, Target};
use crate::app::Editor;
use crate::app::develop::tools::mask_tool::{TILE_GAP, TILE_HEIGHT, note as hint};
use crate::app::extensions::mask_generator::{Offer, Setup};
use crate::app::extensions::viewer_input::Gesture;
use crate::app::ui::design::{self, Tone, radius, space, text};
use eframe::egui;

/// What the top of the Masking drawer said about the selection this frame, so
/// that a generated component's [`Editor::regenerate_ui`] says only the rest:
/// each status is said once.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct Said {
    progress: bool,
    setup: bool,
    failure: bool,
}
impl Said {
    pub(in crate::app) fn any(self) -> bool {
        self.progress || self.setup || self.failure
    }
}

impl Editor {
    /// Whether [`Self::selection_actions`] with `show_tiles == false` will draw
    /// an active progress, prompting, setup or failure card.
    pub(in crate::app) fn selection_has_status_card(&self) -> bool {
        self.selection.running().is_some()
            || self.selection.prompting.is_some()
            || self.selection.prompt.is_some()
            || self.selection.failure.is_some()
    }
    /// Estimated height of the active selection status card above the mask
    /// list, for deciding whether a short drawer should unpin.
    pub(in crate::app) fn selection_status_card_height(&self) -> f32 {
        if self.selection.running().is_some() {
            56.
        } else if self.selection.prompting.is_some() {
            190.
        } else if self.selection.prompt.is_some() {
            210.
        } else if self.selection.failure.is_some() {
            100.
        } else {
            0.
        }
    }
    /// The Select Subject and Select Background actions, with whatever the running or
    /// failed selection has to say. While the first use is being set up, the actions
    /// give way to a card that says what is needed, in order, and does it. When
    /// `show_tiles` is false (masks already exist and creation lives in the Create
    /// New Mask menu), only active progress, setup, clicking or failure cards show.
    /// Returns what it said.
    pub(in crate::app) fn selection_actions(
        &mut self,
        ui: &mut egui::Ui,
        show_tiles: bool,
    ) -> Said {
        if let Some(request) = self.selection.running().cloned() {
            self.selection_progress(ui, &request);
            return Said {
                progress: true,
                ..Said::default()
            };
        }
        if self.selection.prompting.is_some() {
            self.prompting_card(ui);
            // The clicking card says why the last selection failed, with
            // the Try again the drawer's card has.
            return Said {
                failure: true,
                ..Said::default()
            };
        }
        if self.selection.prompt.is_some() {
            self.setup_card(ui);
            return Said {
                setup: true,
                ..Said::default()
            };
        }
        if show_tiles {
            let reason = self.selection_unavailable();
            // Three to a row.
            let tiles = ordered(self.core.extensions.mask_tiles());
            for tiles in tiles.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = TILE_GAP;
                    let w = (ui.available_width() - 2. * TILE_GAP) / 3.;
                    for (offer, why) in tiles {
                        let tip = match offer.feature() {
                            Some(Feature::Subject) => "Mask the photo's main subject".to_string(),
                            Some(Feature::Sky) => "Mask the sky".to_string(),
                            Some(Feature::Background) => {
                                "Mask everything but the photo's main subject".to_string()
                            }
                            None => format!("Mask with {}", offer.name),
                        };
                        let disabled = reason.or(why.as_deref());
                        if self.feature_tile(ui, &offer.name, offer.feature(), w, &tip, disabled) {
                            self.request_selection(Request {
                                generator: offer.clone(),
                                target: Target::NewMask,
                            });
                        }
                    }
                });
            }
            if let Some(why) = reason.filter(|_| !tiles.is_empty()) {
                hint(ui, why);
            }
        }
        let failure = self.selection.failure.clone();
        if let Some(Failed {
            request, failure, ..
        }) = &failure
        {
            self.selection_failure(ui, request.clone(), failure);
        }
        Said {
            failure: failure.is_some(),
            ..Said::default()
        }
    }
    /// One of the Select tiles: an icon over its name, as Lightroom's Add New Mask;
    /// a generator other than Subject's and Sky's (`feature` none) has a plain
    /// frame. Returns whether
    /// it was clicked; when `disabled` says why, it is dimmed and says so on hover.
    fn feature_tile(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        feature: Option<Feature>,
        width: f32,
        tip: &str,
        disabled: Option<&str>,
    ) -> bool {
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let sense = if disabled.is_some() {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, TILE_HEIGHT), sense);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                disabled.is_none(),
                format!("Select {name}"),
            )
        });
        let hot = response.hovered() && disabled.is_none();
        ui.painter().rect_filled(
            rect,
            radius::CONTROL,
            palette.tone(if hot { Tone::OUTLINE } else { Tone::FIELD }),
        );
        let ink = palette.tone(match (disabled.is_some(), hot) {
            (true, _) => Tone::DISABLED,
            (false, true) => Tone::BRIGHT,
            (false, false) => Tone::SOFT,
        });
        let icon = rect.center_top() + egui::vec2(0., 16.);
        match feature {
            Some(feature) => paint_feature_icon(ui.painter(), icon, feature, ink),
            None => paint_generator_icon(ui.painter(), icon, ink),
        }
        // An extension's name may be longer than its tile.
        let mut job = egui::text::LayoutJob::single_section(
            name.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(text::SMALL), ink),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - space::XS).max(0.));
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            rect.center_bottom() - egui::vec2(galley.size().x / 2., 9. + galley.size().y / 2.),
            galley,
            ink,
        );
        crate::app::develop::tools::mask_tool::focus_ring(ui, rect, &response);
        let response = match disabled {
            Some(why) => response.on_hover_text(why),
            None => response
                .on_hover_text(tip)
                .on_hover_cursor(egui::CursorIcon::PointingHand),
        };
        response.clicked()
    }
    /// While aiming: what to do on the photo, and how to finish.
    fn prompting_card(&mut self, ui: &mut egui::Ui) {
        let Some(p) = &self.selection.prompting else {
            return;
        };
        let (name, used, applied) = (
            p.request.generator.name().to_string(),
            p.input.summary(),
            p.applied.is_some(),
        );
        let offer = &p.request.generator;
        let first = if offer.feature().is_some() {
            "Click the subject, or drag a box around it. Each click can be \
             refined with more: click to add, Alt-click to leave out."
                .to_string()
        } else {
            format!(
                "{} Each click can be refined with more: click to add, Alt-click to leave out.",
                offer
                    .hint
                    .as_deref()
                    .unwrap_or("Click it on the photo, or drag a box around it.")
            )
        };
        let accent = egui::Color32::from_rgb(96, 150, 230);
        let failure = self.selection.failure.as_ref().map(|f| f.failure.message());
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(34, 44, 62))
            .stroke(egui::Stroke::new(1.5, accent))
            .corner_radius(radius::CONTROL)
            .inner_margin(design::margin_same(space::M))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Select {name}: click it on the photo"))
                        .strong()
                        .color(egui::Color32::WHITE)
                        .size(text::LABEL),
                );
                ui.add_space(space::XS);
                let small = |text: &str| {
                    egui::RichText::new(text)
                        .size(text::SMALL)
                        .color(egui::Color32::LIGHT_GRAY)
                };
                ui.add(
                    egui::Label::new(small(if applied {
                        "Click more of it to add to it, Alt-click something to leave it out, \
                         or drag a box to start over from the box."
                    } else {
                        &first
                    }))
                    .wrap(),
                );
                ui.add(egui::Label::new(used.color(egui::Color32::LIGHT_GRAY)).wrap());
                if let Some(why) = &failure {
                    ui.colored_label(egui::Color32::from_rgb(230, 170, 90), why);
                }
                ui.add_space(space::XS);
                ui.horizontal_wrapped(|ui| {
                    if crate::app::ui::widgets::primary_button(ui, "Done")
                        .on_hover_text("Escape")
                        .clicked()
                    {
                        self.selection.end_prompting();
                    }
                    if ui
                        .button("Start over")
                        .on_hover_text("Forget the clicks; the next click selects afresh")
                        .clicked()
                    {
                        self.clear_prompt();
                    }
                    if failure.is_some() && ui.button("Try again").clicked() {
                        self.retry_failed_selection();
                    }
                });
            });
    }
    /// Clicks, drags and markers on the photo while aiming. Returns that the tool owns
    /// the pointer.
    pub(in crate::app) fn prompt_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        to_screen: &dyn Fn([f32; 2]) -> egui::Pos2,
        to_image: &dyn Fn(egui::Pos2) -> [f32; 2],
    ) -> bool {
        let busy = self.selection.running().is_some();
        let Some(p) = &mut self.selection.prompting else {
            return true;
        };
        match p
            .input
            .overlay(ui, response, rect, busy, true, to_screen, to_image)
        {
            Some(Gesture::Click { at, positive }) => self.prompt_click(at, positive),
            Some(Gesture::Drag { from, to }) => self.prompt_box(from, to),
            None => {}
        }
        true
    }
    /// What the first use needs, as a highlighted card in the place the actions were:
    /// the steps with the finished ones ticked, and the button for the next: what
    /// the generator said it needs, with Download, its progress and Cancel.
    fn setup_card(&mut self, ui: &mut egui::Ui) {
        let Some(offer) = self
            .selection
            .prompt
            .as_ref()
            .map(|p| p.request().generator.clone())
        else {
            return;
        };
        let setup = match &self.selection.prompt {
            Some(Prompt::Setup { setup, .. }) => Some(setup.clone()),
            _ => None,
        };
        let state = self
            .core
            .extensions
            .mask_setup(&offer.extension, &offer.generator)
            .cloned();
        let accent = egui::Color32::from_rgb(96, 150, 230);
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(34, 44, 62))
            .stroke(egui::Stroke::new(1.5, accent))
            .corner_radius(radius::CONTROL)
            .inner_margin(design::margin_same(space::M))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Before “Select {}” can run", offer.name))
                        .strong()
                        .color(egui::Color32::WHITE)
                        .size(text::LABEL),
                );
                ui.add_space(space::XS);
                let step = |ui: &mut egui::Ui, done: bool, current: bool, text: &str| {
                    ui.horizontal(|ui| {
                        let (mark, color) = if done {
                            ("✓", egui::Color32::from_rgb(110, 200, 130))
                        } else if current {
                            ("▶", accent)
                        } else {
                            ("○", egui::Color32::GRAY)
                        };
                        ui.label(egui::RichText::new(mark).color(color).strong());
                        let text = egui::RichText::new(text).color(if done {
                            egui::Color32::GRAY
                        } else {
                            egui::Color32::WHITE
                        });
                        ui.add(egui::Label::new(text).wrap());
                    });
                };
                if let Some(setup) = &setup {
                    step(
                        ui,
                        false,
                        true,
                        &format!(
                            "Download {} ({} MB)",
                            setup.what,
                            setup.bytes.div_ceil(1_000_000)
                        ),
                    );
                }
                ui.add_space(space::S);
                if setup.is_none() {
                    return;
                }
                self.download_step(ui, &offer, state);
            });
    }
    /// The download a generator needs: its progress and Cancel while it runs,
    /// why it stopped when it failed, and Download.
    fn download_step(&mut self, ui: &mut egui::Ui, offer: &Offer, state: Option<Setup>) {
        match state {
            Some(Setup::Running { done, text }) => {
                let label = text.unwrap_or_else(|| "Downloading…".into());
                match done {
                    Some(done) => {
                        ui.add(
                            egui::ProgressBar::new(done as f32)
                                .desired_width(ui.available_width())
                                .text(label),
                        );
                    }
                    None => {
                        ui.horizontal(|ui| {
                            // Light in any theme, as the card is dark in any.
                            let light = egui::Color32::LIGHT_GRAY;
                            let (rect, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(14.), egui::Sense::hover());
                            crate::app::ui::widgets::paint_spinner(ui, rect, Some(light));
                            ui.add(
                                egui::Label::new(egui::RichText::new(label).color(light)).wrap(),
                            );
                        });
                    }
                }
                if ui.button("Cancel download").clicked() {
                    self.core
                        .extensions
                        .cancel_mask_setup(&offer.extension, &offer.generator);
                }
                return;
            }
            Some(Setup::Failed(why)) => {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("The download stopped: {why}"))
                            .size(text::SMALL)
                            .color(egui::Color32::from_rgb(230, 170, 90)),
                    )
                    .wrap(),
                );
                ui.add_space(space::XS);
            }
            None => {}
        }
        // Subject's and Sky's models run on this computer, unless a remote
        // worker answers, when nothing is asked to be downloaded.
        if offer.feature().is_some() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "The model runs on this computer; no photo leaves it. It is a one-time \
                         download and needs about that much free disk space.",
                    )
                    .size(text::SMALL)
                    .color(egui::Color32::LIGHT_GRAY),
                )
                .wrap(),
            );
            ui.add_space(space::S);
        }
        ui.horizontal_wrapped(|ui| {
            if crate::app::ui::widgets::primary_button(ui, "Download").clicked() {
                self.setup_generator(offer);
            }
            if ui.button("Not now").clicked() {
                self.selection.prompt = None;
            }
        });
    }
    fn selection_progress(&mut self, ui: &mut egui::Ui, request: &Request) {
        // Wrapped, so that neither a long name nor a worker's text pushes the
        // drawer past its column.
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(design::size::CONTROL);
            ui.spacing_mut().interact_size.y = design::size::CONTROL;
            ui.spacing_mut().button_padding.y = space::XXS;
            crate::app::ui::widgets::spinner(ui, 14.);
            // No percentage: the runtime reports none for a run. Where it
            // runs, when the program says (a remote worker).
            let where_at = self
                .core
                .extensions
                .mask_progress(&request.generator.extension)
                .map(|text| format!(" ({text})"))
                .unwrap_or_default();
            ui.label(format!(
                "Finding the {}…{where_at}",
                request.generator.name().to_lowercase()
            ))
            .on_hover_text(
                "The first selection on a photo takes a few seconds; the next ones are quick",
            );
            if ui
                .button("Cancel")
                .on_hover_text("Stop selecting; the photo is left as it was")
                .clicked()
            {
                self.cancel_selection();
            }
        });
    }
    fn selection_failure(&mut self, ui: &mut egui::Ui, request: Request, failure: &Failure) {
        hint(ui, &failure.message());
        let builtin = request.generator.feature().is_some();
        if *failure == Failure::NoSubject && builtin {
            hint(
                ui,
                "Automatic selection knows people and animals. For anything else, click it yourself.",
            );
        }
        let aim = matches!(failure, Failure::NoSubject | Failure::NothingFound)
            && request.generator.takes_prompt();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding.x = space::XS;
            let label = if builtin {
                "Click the subject…"
            } else {
                "Click it on the photo…"
            };
            if aim
                && crate::app::ui::widgets::primary_button(ui, label).clicked()
                && let Some(request) = self.take_failed_request()
            {
                self.begin_aiming(request);
            }
            if ui.button("Try again").clicked() {
                self.retry_failed_selection();
            }
            if ui.button("Dismiss").clicked() {
                self.selection.failure = None;
            }
        });
    }
    /// Subject, Sky, Background and extension generator entries for the Create
    /// New Mask menu (`component` is `None`) or a mask's Add, Subtract and
    /// Intersect menus (`component` is `Some((mask, op))`).
    pub(in crate::app) fn selection_menu(
        &mut self,
        ui: &mut egui::Ui,
        component: Option<(usize, crate::model::masks::MaskOp)>,
    ) {
        let busy = if self.selection.running().is_some() {
            Some("Another selection is running")
        } else if self.selection.prompting.is_some() {
            Some("Finish clicking first: Done or Escape")
        } else if self.selection.prompt.is_some() {
            Some("Set up or dismiss the selection above first")
        } else {
            None
        };
        let shared_reason = self.selection_unavailable().or(busy);
        let tiles: Vec<_> = ordered(self.core.extensions.mask_tiles())
            .into_iter()
            .filter(|(offer, _)| component.is_none() || offer.takes_none())
            .collect();
        if !tiles.is_empty() {
            crate::app::ui::widgets::menu_separator(ui);
        }
        for (generator, why) in &tiles {
            let why = shared_reason.map(str::to_string).or_else(|| why.clone());
            let enabled = why.is_none();
            let kind = match generator.feature() {
                Some(Feature::Subject) => {
                    Some(crate::app::develop::tools::mask_tool::Kind::Subject)
                }
                Some(Feature::Sky) => Some(crate::app::develop::tools::mask_tool::Kind::Sky),
                Some(Feature::Background) => {
                    Some(crate::app::develop::tools::mask_tool::Kind::Background)
                }
                None => None,
            };
            let response = crate::app::ui::widgets::menu_item_with_custom_icon(
                ui,
                generator.name(),
                generator.name(),
                "",
                enabled,
                false,
                |painter, c, color, _| match kind {
                    Some(kind) => {
                        crate::app::develop::tools::mask_tool::kind_icon_colored(
                            painter, c, kind, color,
                        );
                    }
                    None => paint_generator_icon_scaled(painter, c, color, 0.62),
                },
            );
            let response = match &why {
                Some(why) if !enabled => response.on_hover_text(why),
                _ => response,
            };
            if enabled && response.clicked() {
                let target = match component {
                    None => Some(Target::NewMask),
                    Some((mask, op)) => self
                        .core
                        .document
                        .edit
                        .mask_id(mask)
                        .map(|mask| Target::Component { mask, op }),
                };
                if let Some(target) = target {
                    self.request_selection(Request {
                        generator: generator.clone(),
                        target,
                    });
                }
                ui.close();
            }
        }
        if !tiles.is_empty()
            && let Some(why) = shared_reason
        {
            crate::app::ui::widgets::menu_note(ui, why);
        }
    }
    /// Regenerate and, for generators that take clicks, Refine with clicks…,
    /// as rows of generated component `component`'s menu in `mask`. When they
    /// can't run (the generator's extension disabled or missing, or another
    /// selection under way), they show disabled with why under them. Returns
    /// whether one was chosen.
    pub(in crate::app) fn regenerate_menu_items(
        &mut self,
        ui: &mut egui::Ui,
        mask: usize,
        component: usize,
        generator: Result<Offer, String>,
    ) -> bool {
        use crate::app::ui::widgets::menu_item;
        let why = self
            .selection_unavailable()
            .map(str::to_string)
            .or_else(|| generator.as_ref().err().cloned())
            .or_else(|| {
                self.selection
                    .running()
                    .is_some()
                    .then(|| "Another selection is running".to_string())
            })
            .or_else(|| {
                self.selection
                    .prompting
                    .is_some()
                    .then(|| "Finish clicking on the photo first".to_string())
            });
        let (auto, prompt) = match &generator {
            Ok(g) => (g.takes_none(), g.takes_prompt()),
            // Shown, disabled, so the user learns why.
            Err(_) => (true, true),
        };
        let free = why.is_none();
        if auto
            && menu_item(ui, "Regenerate", "", free, false)
            && let Ok(generator) = &generator
            && let Some(mask) = self.core.document.edit.mask_id(mask)
        {
            // Only this part of the mask is replaced; its other parts and the
            // adjustments stay.
            self.request_selection(Request {
                generator: generator.clone(),
                target: Target::Regenerate { mask, component },
            });
            return true;
        }
        if prompt && menu_item(ui, "Refine with clicks…", "", free, false) {
            self.begin_refining(mask, component);
            return true;
        }
        if let Some(why) = why {
            crate::app::ui::widgets::menu_note(ui, &why);
        }
        false
    }
    /// The selected generated component's source, Regenerate and, for generators
    /// that take clicks, aiming with them. When the generator that made it can't run
    /// (its extension disabled or missing), both show disabled with why. Below them,
    /// what the selection has to say that the drawer's top has not `said`.
    pub(in crate::app) fn regenerate_ui(
        &mut self,
        ui: &mut egui::Ui,
        mask: usize,
        component: usize,
        generator: Result<Offer, String>,
        source: &str,
        said: Said,
    ) {
        hint(ui, source);
        let reason = self
            .selection_unavailable()
            .map(str::to_string)
            .or_else(|| generator.as_ref().err().cloned());
        let busy = self.selection.running().is_some();
        let free = reason.is_none() && !busy && self.selection.prompting.is_none();
        let (auto, prompt) = match &generator {
            Ok(g) => (g.takes_none(), g.takes_prompt()),
            // Shown, disabled, so the user learns why.
            Err(_) => (true, true),
        };
        ui.horizontal_wrapped(|ui| {
            if auto {
                let regenerate = ui.add_enabled(free, egui::Button::new("Regenerate"));
                let regenerate = match &reason {
                    Some(why) => regenerate.on_disabled_hover_text(why),
                    None => regenerate.on_hover_text(
                        "Find it again and replace only this part of the mask; its other parts \
                         and the adjustments stay",
                    ),
                };
                if regenerate.clicked()
                    && let Ok(generator) = &generator
                    && let Some(mask) = self.core.document.edit.mask_id(mask)
                {
                    self.request_selection(Request {
                        generator: generator.clone(),
                        target: Target::Regenerate { mask, component },
                    });
                }
            }
            if prompt {
                let refine = ui.add_enabled(free, egui::Button::new("Refine with clicks…"));
                let refine = match &reason {
                    Some(why) => refine.on_disabled_hover_text(why),
                    None => refine.on_hover_text(
                        "Click on the photo to add to this selection, Alt-click to leave \
                         something out",
                    ),
                };
                if refine.clicked() {
                    self.begin_refining(mask, component);
                }
            }
        });
        if let Some(why) = generator.as_ref().err() {
            hint(ui, why);
        }
        if !said.progress
            && let Some(request) = self.selection.running().cloned()
        {
            self.selection_progress(ui, &request);
        }
        if !said.failure
            && let Some(Failed {
                request, failure, ..
            }) = self.selection.failure.clone()
        {
            self.selection_failure(ui, request, &failure);
        }
        // While a selection runs, the top shows its progress in the setup
        // card's place: the card is here.
        if !said.setup && self.selection.prompt.is_some() {
            self.setup_card(ui);
        }
    }
}

/// The tiles as the drawer shows them: Subject, Sky and Background first, in
/// that order, then the others as their extensions list them.
pub(super) fn ordered(mut tiles: Vec<(Offer, Option<String>)>) -> Vec<(Offer, Option<String>)> {
    tiles.sort_by_key(|(offer, _)| match offer.feature() {
        Some(Feature::Subject) => 0,
        Some(Feature::Sky) => 1,
        Some(Feature::Background) => 2,
        None => 3,
    });
    tiles
}

/// A generator's icon: the dashed frame, with a spark in it.
fn paint_generator_icon(painter: &egui::Painter, c: egui::Pos2, ink: egui::Color32) {
    paint_generator_icon_scaled(painter, c, ink, 1.);
}

/// A generator's icon at `scale` (1.0 for large tiles, smaller for compact
/// inline slots).
fn paint_generator_icon_scaled(
    painter: &egui::Painter,
    c: egui::Pos2,
    ink: egui::Color32,
    scale: f32,
) {
    let stroke = egui::Stroke::new((1.2 * scale).max(1.), ink);
    let (w, h) = (11. * scale, 9.5 * scale);
    let corners = [
        c + egui::vec2(-w, -h),
        c + egui::vec2(w, -h),
        c + egui::vec2(w, h),
        c + egui::vec2(-w, h),
        c + egui::vec2(-w, -h),
    ];
    painter.add(egui::Shape::dashed_line(
        &corners,
        stroke,
        2.2 * scale,
        1.8 * scale,
    ));
    painter.circle_filled(c, 2.4 * scale, ink);
    for i in 0..4 {
        let t = std::f32::consts::FRAC_PI_2 * i as f32;
        let d = egui::vec2(t.cos(), t.sin());
        painter.line_segment([c + d * (4. * scale), c + d * (6.5 * scale)], stroke);
    }
}

/// An icon for each selection, in a dashed frame as Lightroom draws them: a head and
/// shoulders, a sky over a hill, and the frame with the head and shoulders cut out.
pub(in crate::app) fn paint_feature_icon(
    painter: &egui::Painter,
    c: egui::Pos2,
    feature: Feature,
    ink: egui::Color32,
) {
    paint_feature_icon_scaled(painter, c, feature, ink, 1.);
}

/// [`paint_feature_icon`] at `scale` (1.0 for large tiles, smaller for compact
/// inline slots).
pub(in crate::app) fn paint_feature_icon_scaled(
    painter: &egui::Painter,
    c: egui::Pos2,
    feature: Feature,
    ink: egui::Color32,
    scale: f32,
) {
    let compact = scale < 0.85;
    let (w, h) = if compact {
        (7.5, 6.5)
    } else {
        (11. * scale, 9.5 * scale)
    };
    let frame_ink = if compact {
        ink.gamma_multiply(0.65)
    } else {
        ink
    };
    let stroke = egui::Stroke::new(if compact { 1. } else { (1.2 * scale).max(1.) }, frame_ink);
    let corners = [
        c + egui::vec2(-w, -h),
        c + egui::vec2(w, -h),
        c + egui::vec2(w, h),
        c + egui::vec2(-w, h),
        c + egui::vec2(-w, -h),
    ];
    painter.add(egui::Shape::dashed_line(
        &corners,
        stroke,
        if compact { 2. } else { 2.2 * scale },
        if compact { 1.5 } else { 1.8 * scale },
    ));
    let glyph = if compact { 0.68 } else { scale };
    // A head and shoulders, centred in the frame.
    let person = |color: egui::Color32, s: f32| {
        painter.circle_filled(c + egui::vec2(0., -2.6 * s), 2.7 * s, color);
        painter.add(egui::Shape::convex_polygon(
            (0..=12)
                .map(|i| {
                    let t = std::f32::consts::PI * i as f32 / 12.;
                    c + egui::vec2(-t.cos() * 5.6 * s, (6.4 - t.sin() * 4.8) * s)
                })
                .collect(),
            color,
            egui::Stroke::NONE,
        ));
    };
    match feature {
        Feature::Subject => person(ink, glyph),
        Feature::Sky => {
            // A cloud inside the dashed frame: horizontally distinct from
            // Subject's head-and-shoulders even at compact list sizes.
            let s = glyph;
            painter.rect_filled(
                egui::Rect::from_min_max(
                    c + egui::vec2(-5.4 * s, 0.8 * s),
                    c + egui::vec2(5.4 * s, 4.4 * s),
                ),
                1.8 * s,
                ink,
            );
            painter.circle_filled(c + egui::vec2(-3.4 * s, 1.4 * s), 2.6 * s, ink);
            painter.circle_filled(c + egui::vec2(-0.3 * s, -0.8 * s), 3.4 * s, ink);
            painter.circle_filled(c + egui::vec2(3.5 * s, 1.4 * s), 2.4 * s, ink);
        }
        Feature::Background => {
            let inset = if compact { 1.6 } else { 1.5 * scale };
            painter.rect_filled(
                egui::Rect::from_center_size(c, egui::vec2(2. * (w - inset), 2. * (h - inset))),
                1.,
                ink.gamma_multiply(0.6),
            );
            // The subject cut out of it in the panel's own ground.
            let bg = crate::app::ui::theme::palette(painter.ctx()).tone(Tone::PANEL);
            person(bg, if compact { 0.62 } else { scale });
        }
    }
}
