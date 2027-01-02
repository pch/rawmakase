//! The Masking drawer's side of the extensions' mask generators, Subject, Sky
//! and Background among them: their tiles, what they are waiting for, and
//! what went wrong. Everything stays in the drawer; a selection that fails or
//! is cancelled leaves the photo as it was. The bundled AI masks' tiles keep
//! the icons, order and wording Select Subject always had.
use super::{Failed, Failure, Feature, LastPick, Prompt, Request, Target};
use crate::app::Editor;
use crate::app::develop::tools::mask_tool::{TILE_GAP, TILE_HEIGHT, note as hint};
use crate::app::extensions::mask_generator::{Offer, Setup};
use crate::app::extensions::viewer_input::Gesture;
use crate::app::ui::design::{self, Tone, radius, space, text};
use eframe::egui;
use rawmakase_extensions::protocol::method::{MaskEdge, MaskEdgeMode};

/// What the top of the Masking drawer said about the selection this frame, so
/// that a generated component's [`Editor::regenerate_ui`] says only the rest:
/// each status is said once.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct Said {
    setup: bool,
    failure: bool,
    tiles: bool,
}
impl Said {
    pub(in crate::app) fn any(self) -> bool {
        self.setup || self.failure
    }
    /// Whether [`Editor::selection_actions`] drew anything (tiles or a card).
    pub(in crate::app) fn drew(self) -> bool {
        self.any() || self.tiles
    }
}

impl Editor {
    /// Whether [`Self::selection_actions`] with `show_tiles == false` will draw
    /// an active prompting, setup or failure card. Running progress sits in the
    /// Masking header band so starting or finishing a selection never shifts
    /// the drawer's contents.
    pub(in crate::app) fn selection_has_status_card(&self) -> bool {
        self.selection.waits_for_a_part()
            || self.selection.prompt.is_some()
            || self.selection.failure.is_some()
    }
    /// Estimated height of the active selection status card above the mask
    /// list, for deciding whether a short drawer should unpin.
    pub(in crate::app) fn selection_status_card_height(&self) -> f32 {
        if self.selection.waits_for_a_part() {
            190.
        } else if self.selection.prompt.is_some() {
            210.
        } else if self.selection.failure.is_some() {
            100.
        } else {
            0.
        }
    }
    /// Quiet inline progress indicator on the right side of the `MASKING`
    /// header band while a selection is running, with a cancel button and a
    /// hover tooltip for details. Keeps the drawer layout completely still.
    pub(in crate::app) fn selection_header_progress(
        &mut self,
        ui: &mut egui::Ui,
        header: egui::Rect,
    ) {
        let Some(request) = self.selection.running().cloned() else {
            return;
        };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let where_at = self
            .core
            .extensions
            .mask_progress(&request.generator.extension)
            .map(str::to_owned);
        let label = format!("Finding the {}…", request.generator.name().to_lowercase());
        let tip = match where_at {
            Some(where_at) => format!(
                "{where_at}\nThe first selection on a photo takes a few seconds; \
                 the next ones are quick"
            ),
            None => "The first selection on a photo takes a few seconds; \
                     the next ones are quick"
                .to_owned(),
        };
        // Reserve the left side of the band for the "MASKING" caption.
        let right_band = egui::Rect::from_min_max(
            egui::pos2((header.left() + 76.).min(header.right()), header.top()),
            egui::pos2(
                (header.right() - space::XS).max(header.left()),
                header.bottom(),
            ),
        );
        let mut cancel_clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right_band)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let (cancel_rect, cancel_resp) =
                    ui.allocate_exact_size(egui::Vec2::splat(18.), egui::Sense::click());
                if cancel_resp.hovered() {
                    ui.painter().rect_filled(
                        cancel_rect,
                        radius::CONTROL,
                        palette.tone(Tone::FIELD),
                    );
                }
                let ink = if cancel_resp.hovered() {
                    palette.tone(Tone::BRIGHT)
                } else {
                    palette.tone(Tone::MUTED)
                };
                crate::app::ui::icons::paint_at(
                    ui.painter(),
                    crate::app::ui::icons::Icon::Close,
                    cancel_rect.center(),
                    11.,
                    ink,
                );
                let cancel_resp = cancel_resp
                    .on_hover_text("Cancel selection · Esc")
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                cancel_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Cancel")
                });
                if cancel_resp.clicked() {
                    cancel_clicked = true;
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(label)
                            .size(text::MICRO)
                            .color(palette.tone(Tone::SOFT)),
                    )
                    .truncate(),
                )
                .on_hover_text(tip);
                let (spin_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(11.), egui::Sense::hover());
                crate::app::ui::widgets::paint_spinner(
                    ui,
                    spin_rect,
                    Some(palette.tone(Tone::SOFT)),
                );
            },
        );
        if cancel_clicked {
            self.cancel_selection();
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
        if self.selection.waits_for_a_part() {
            self.waiting_card(ui);
            // The waiting card says why the last selection failed, with
            // the Try again the drawer's card has.
            return Said {
                failure: true,
                ..Said::default()
            };
        }
        if self.selection.prompt.is_some() {
            self.setup_card(ui, false);
            return Said {
                setup: true,
                ..Said::default()
            };
        }
        let mut drew_tiles = false;
        if show_tiles {
            let reason = self.selection_unavailable();
            let tiles = ordered(self.core.extensions.mask_tiles());
            if !tiles.is_empty() {
                drew_tiles = true;
                let cols = if tiles.len() == 1 { 1 } else { 2 };
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = TILE_GAP;
                    for row in tiles.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = TILE_GAP;
                            let w =
                                (ui.available_width() - (cols - 1) as f32 * TILE_GAP) / cols as f32;
                            for (offer, why) in row {
                                let tip = match offer.feature() {
                                    Some(Feature::Subject) => {
                                        "Mask the photo's main subject".to_string()
                                    }
                                    Some(Feature::Sky) => "Mask the sky".to_string(),
                                    Some(Feature::Background) => {
                                        "Mask everything but the photo's main subject".to_string()
                                    }
                                    Some(Feature::Object) => {
                                        "Mask anything you click, or drag a box around".to_string()
                                    }
                                    None => format!("Mask with {}", offer.name),
                                };
                                let disabled = reason.or(why.as_deref());
                                if self.feature_tile(
                                    ui,
                                    &offer.name,
                                    offer.feature(),
                                    w,
                                    &tip,
                                    disabled,
                                ) {
                                    self.request_selection(Request {
                                        generator: offer.clone(),
                                        target: Target::NewMask,
                                    });
                                }
                            }
                        });
                    }
                });
                if let Some(why) = reason {
                    hint(ui, why);
                }
            }
        }
        let failure = self.selection.failure.clone();
        if let Some(Failed {
            request, failure, ..
        }) = &failure
        {
            self.selection_failure(ui, request.clone(), failure, false);
        }
        Said {
            failure: failure.is_some(),
            tiles: drew_tiles,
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
            (false, false) => Tone::TEXT,
        });
        let icon = rect.center_top() + egui::vec2(0., 18.);
        match feature {
            Some(feature) => paint_feature_icon(ui.painter(), icon, feature, ink),
            None => paint_generator_icon(ui.painter(), icon, ink),
        }
        // An extension's name may be longer than its tile.
        let mut job = egui::text::LayoutJob::single_section(
            name.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(text::LABEL), ink),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - space::M).max(0.));
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            rect.center_bottom() - egui::vec2(galley.size().x / 2., 13. + galley.size().y / 2.),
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
    /// While a tile or menu waits for the first part: what to do on the
    /// photo, as a gradient's hint says, and Cancel.
    fn waiting_card(&mut self, ui: &mut egui::Ui) {
        let Some(p) = &self.selection.prompting else {
            return;
        };
        let offer = &p.request.generator;
        let name = offer.name().to_string();
        let how = offer
            .hint
            .clone()
            .unwrap_or_else(|| "Click an object on the photo, or drag a box around it".into());
        let how = format!("{}.", how.trim_end_matches('.'));
        let failure = self.selection.failure.as_ref().map(|f| f.failure.message());
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let tone = if failure.is_some() {
            CardTone::Warning
        } else {
            CardTone::Info
        };
        status_card(ui, tone, false, design::margin_same(space::M), |ui| {
            ui.label(
                egui::RichText::new(format!("Select {name}"))
                    .strong()
                    .color(palette.tone(Tone::BRIGHT))
                    .size(text::LABEL),
            );
            if let Some(why) = &failure {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(why)
                            .size(text::SMALL)
                            .color(palette.warning()),
                    )
                    .wrap(),
                );
            } else {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(how)
                            .size(text::SMALL)
                            .color(palette.tone(Tone::SOFT)),
                    )
                    .wrap(),
                );
            }
            ui.add_space(space::XXS);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                if failure.is_some() && card_button(ui, "Try again", false).clicked() {
                    self.retry_failed_selection();
                }
                if card_button(ui, "Cancel", false)
                    .on_hover_text("Escape")
                    .clicked()
                {
                    self.selection.cancel_waiting();
                }
            });
        });
    }
    /// Clicks and drags on the photo while picking parts: Shift selects
    /// another part, and a click on a mask's pin selects that mask. Only the
    /// box being dragged is drawn; completed selections show through the mask
    /// overlay rather than leaving boxes behind. Returns that the tool owns
    /// the pointer.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn prompt_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        area: egui::Rect,
        pins: &[(usize, egui::Pos2)],
        to_screen: &dyn Fn([f32; 2]) -> egui::Pos2,
        to_image: &dyn Fn(egui::Pos2) -> [f32; 2],
        spent: bool,
    ) -> bool {
        let busy = self.selection.running().is_some();
        let refining = self.selection.is_refining_pick();
        let selected = self.selected_mask();
        let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
        let deselect = self.selection.deselect || alt;
        let clip = area.intersect(ui.clip_rect());
        let popup = if (!busy || refining) && !response.dragged() && !response.drag_stopped() {
            self.active_pick_mut()
                .map(|last| draw_scope_popup(ui, clip, last, to_screen))
                .unwrap_or_default()
        } else {
            PopupOutcome::default()
        };
        let over_popup = popup.over_popup;
        let Some(p) = &mut self.selection.prompting else {
            return true;
        };
        p.viewport = visible_image_rect(clip, to_image);
        let parts = &mut p.parts;
        let pin_at = |pos: egui::Pos2| {
            pins.iter()
                .find(|(_, at)| at.distance(pos) < 9.)
                .map(|(i, _)| *i)
        };
        let hovered_pin = if over_popup {
            None
        } else {
            response.hover_pos().and_then(pin_at)
        };
        let pin = hovered_pin.filter(|_| !spent && response.clicked());
        let idle_cursor = if hovered_pin.is_some() {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        };
        let gesture = if spent {
            parts.pointer.cancel_drag();
            None
        } else if over_popup {
            None
        } else {
            parts
                .pointer
                .gesture(ui, response, busy, true, idle_cursor, to_image)
        };
        parts.pointer.draw(ui, response, area, deselect, to_screen);
        if response.hover_pos().is_some_and(|p| clip.contains(p)) || response.dragged() {
            for (i, at) in pins {
                crate::app::develop::tools::overlay::pin(ui.painter(), *at, selected == Some(*i));
            }
        }
        if !busy
            && !over_popup
            && hovered_pin.is_none()
            && !response.dragged()
            && let Some(pos) = response.hover_pos().filter(|p| clip.contains(*p))
        {
            draw_cursor_mode_badge(&ui.painter().with_clip_rect(clip), pos, deselect);
        }
        if let Some(i) = popup.chosen_candidate {
            self.select_candidate(i);
            return true;
        }
        if let Some(edge) = popup.commit_edge {
            self.refine_last_pick(edge);
            return true;
        }
        if let Some(i) = pin {
            self.select_mask(Some(i), Some(0));
            return true;
        }
        match gesture {
            Some(Gesture::Click { at, positive: true }) if shift => self.add_part_click(at),
            Some(Gesture::Click { at, positive }) => self.prompt_click(at, positive),
            Some(Gesture::Drag { from, to }) if alt => self.deselect_box(from, to),
            Some(Gesture::Drag { from, to }) if shift => self.add_part_box(from, to),
            Some(Gesture::Drag { from, to }) => self.prompt_box(from, to),
            None => {}
        }
        true
    }
    /// What the first use needs, as a card in the place the actions were:
    /// what the generator said it needs, with Download, its progress and Cancel.
    fn setup_card(&mut self, ui: &mut egui::Ui, nested: bool) {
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
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let tone = if matches!(state, Some(Setup::Failed(_))) {
            CardTone::Warning
        } else {
            CardTone::Info
        };
        status_card(ui, tone, nested, design::margin_same(space::M), |ui| {
            ui.label(
                egui::RichText::new(format!("Before “Select {}” can run", offer.name))
                    .strong()
                    .color(palette.tone(Tone::BRIGHT))
                    .size(text::LABEL),
            );
            if let Some(setup) = &setup {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "Download {} ({} MB)",
                            setup.what,
                            setup.bytes.div_ceil(1_000_000)
                        ))
                        .size(text::SMALL)
                        .color(palette.tone(Tone::TEXT)),
                    )
                    .wrap(),
                );
            }
            if setup.is_none() {
                return;
            }
            self.download_step(ui, &offer, state);
        });
    }
    /// The download a generator needs: its progress and Cancel while it runs,
    /// why it stopped when it failed, and Download.
    fn download_step(&mut self, ui: &mut egui::Ui, offer: &Offer, state: Option<Setup>) {
        let palette = crate::app::ui::theme::palette(ui.ctx());
        match state {
            Some(Setup::Running { done, text }) => {
                let label = text.unwrap_or_else(|| "Downloading…".into());
                match done {
                    Some(done) => {
                        ui.add(
                            egui::ProgressBar::new(done as f32)
                                .desired_width(ui.available_width())
                                .desired_height(16.)
                                .text(egui::RichText::new(label).size(text::MICRO)),
                        );
                    }
                    None => {
                        ui.horizontal(|ui| {
                            let ink = palette.tone(Tone::SOFT);
                            let (rect, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(12.), egui::Sense::hover());
                            crate::app::ui::widgets::paint_spinner(ui, rect, Some(ink));
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(label).size(text::SMALL).color(ink),
                                )
                                .wrap(),
                            );
                        });
                    }
                }
                ui.add_space(space::XXS);
                if card_button(ui, "Cancel download", false).clicked() {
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
                            .color(palette.warning()),
                    )
                    .wrap(),
                );
            }
            None => {}
        }
        // Subject's and Sky's models run on this computer, unless a remote
        // worker answers, when nothing is asked to be downloaded.
        if offer.feature().is_some() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "Runs locally on this computer — your photos are never uploaded. \
                         One-time download.",
                    )
                    .size(text::SMALL)
                    .color(palette.tone(Tone::SOFT)),
                )
                .wrap(),
            );
        }
        ui.add_space(space::XXS);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            if card_button(ui, "Download", true).clicked() {
                self.setup_generator(offer);
            }
            if card_button(ui, "Not now", false).clicked() {
                self.selection.prompt = None;
            }
        });
    }
    fn selection_failure(
        &mut self,
        ui: &mut egui::Ui,
        request: Request,
        failure: &Failure,
        nested: bool,
    ) {
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let builtin = request.generator.feature().is_some();
        // What found nothing by itself can be picked as an Object instead,
        // for the same mask, inverted as it would have been.
        let object = (matches!(failure, Failure::NoSubject | Failure::NothingFound)
            && request.generator.takes_none()
            && !matches!(request.target, Target::Regenerate { .. }))
        .then(|| {
            self.core
                .extensions
                .mask_generator(
                    crate::model::masks::FEATURE_OBJECT,
                    request.generator.invert,
                )
                .ok()
        })
        .flatten();
        status_card(
            ui,
            CardTone::Warning,
            nested,
            design::margin_same(space::M),
            |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(failure.message())
                            .size(text::SMALL)
                            .color(palette.warning()),
                    )
                    .wrap(),
                );
                if *failure == Failure::NoSubject && builtin && object.is_some() {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "Automatic selection detects people and animals. For anything \
                                 else, use Select Object.",
                            )
                            .size(text::SMALL)
                            .color(palette.tone(Tone::SOFT)),
                        )
                        .wrap(),
                    );
                }
                ui.add_space(space::XXS);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    if let Some(object) = object
                        && card_button(ui, "Select Object", true).clicked()
                        && let Some(failed) = self.take_failed_request()
                    {
                        self.selection.failure = None;
                        self.begin_aiming(Request {
                            generator: object,
                            target: failed.target,
                        });
                    }
                    if card_button(ui, "Try again", false).clicked() {
                        self.retry_failed_selection();
                    }
                    if card_button(ui, "Dismiss", false).clicked() {
                        self.selection.failure = None;
                    }
                });
            },
        );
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
        } else if self.selection.prompt.is_some() {
            Some("Set up or dismiss the selection above first")
        } else {
            None
        };
        let shared_reason = self.selection_unavailable().or(busy);
        // A generator that only aims joins a mask too: its parts take the
        // menu's Add, Subtract or Intersect.
        let tiles: Vec<_> = ordered(self.core.extensions.mask_tiles());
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
                Some(Feature::Object) => Some(crate::app::develop::tools::mask_tool::Kind::Object),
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
                    if component.is_some() {
                        self.compose_selected_mask();
                    }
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
    /// Regenerate, for generators that find what they mask by themselves,
    /// as a row of generated component `component`'s menu in `mask`. When it
    /// can't run (the generator's extension disabled or missing, or another
    /// selection under way), it shows disabled with why under it. Returns
    /// whether it was chosen.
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
            });
        // Shown disabled when the generator is missing, so the user learns why.
        let auto = generator.as_ref().map_or(true, Offer::takes_none);
        if !auto {
            return false;
        }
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
        if let Some(why) = why {
            crate::app::ui::widgets::menu_note(ui, &why);
        }
        false
    }
    /// Controls for the selected generated component: optional third-party
    /// extension provenance, Regenerate for a generator that finds what it
    /// masks by itself, or Select / Deselect and picking hints for one that
    /// takes clicks (an Object). When the generator that made it can't run
    /// (its extension disabled or missing), Regenerate shows disabled with
    /// why. Below them, what the selection has to say that the drawer's top
    /// has not `said`.
    pub(in crate::app) fn regenerate_ui(
        &mut self,
        ui: &mut egui::Ui,
        mask: usize,
        component: usize,
        generator: Result<Offer, String>,
        source: Option<&str>,
        said: Said,
    ) {
        if let Some(source) = source
            && generator.as_ref().err().map(String::as_str) != Some(source)
        {
            hint(ui, source);
        }
        let reason = self
            .selection_unavailable()
            .map(str::to_string)
            .or_else(|| generator.as_ref().err().cloned());
        let busy = self.selection.running().is_some();
        let free = reason.is_none() && !busy;
        // Shown disabled when the generator is missing, so the user learns why.
        let auto = generator.as_ref().map_or(true, Offer::takes_none);
        if !auto && generator.is_ok() {
            let n = self
                .selection
                .prompting
                .as_ref()
                .map_or(0, |p| p.parts.parts.len());
            let parts = match n {
                0 | 1 => String::new(),
                n => format!(" {n} parts."),
            };
            let alt = ui.input(|i| i.modifiers.alt);
            let mut shown = self.selection.deselect || alt;
            ui.add_enabled_ui(reason.is_none(), |ui| {
                if crate::app::ui::widgets::segmented(
                    ui,
                    &mut shown,
                    &[(false, "Select"), (true, "Deselect")],
                    ui.available_width(),
                ) {
                    self.selection.deselect = shown;
                }
            });
            if let Some(why) = &reason {
                hint(ui, why);
            } else {
                let how = if shown {
                    "Click or drag a box over an area to remove it."
                } else {
                    "Click or drag a box to reselect. Shift adds a part; Alt deselects."
                };
                hint(ui, &format!("{how}{parts}"));
            }
        }
        if auto {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding = design::button::COMPACT;
                ui.spacing_mut().interact_size.y = design::size::CONTROL;
                let regenerate = ui.add_enabled(
                    free,
                    egui::Button::new(egui::RichText::new("Regenerate").size(text::SMALL))
                        .min_size(egui::vec2(0., design::size::CONTROL)),
                );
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
            });
        }
        if let Some(why) = generator.as_ref().err() {
            let palette = crate::app::ui::theme::palette(ui.ctx());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(why)
                        .size(text::SMALL)
                        .color(palette.warning()),
                )
                .wrap(),
            );
        }
        if !said.failure
            && let Some(Failed {
                request, failure, ..
            }) = self.selection.failure.clone()
        {
            self.selection_failure(ui, request, &failure, true);
        }
        // While a selection runs, its progress is in the Masking header, so
        // the setup card stays at the top unless something else claimed it.
        if !said.setup && self.selection.prompt.is_some() {
            self.setup_card(ui, true);
        }
    }
}

/// Accent role of a temporary status card in the Masking drawer.
#[derive(Clone, Copy)]
enum CardTone {
    Info,
    Warning,
}

/// A theme-aware card for temporary selection status (waiting, setup, or
/// failure). When `nested` inside another `Tone::CARD` (such as a part's
/// settings card), uses `Tone::BAR` with a smaller corner radius so it reads
/// as an inset rather than a card inside an identical card.
fn status_card(
    ui: &mut egui::Ui,
    tone: CardTone,
    nested: bool,
    margin: egui::Margin,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let palette = crate::app::ui::theme::palette(ui.ctx());
    let fill = palette.tone(if nested { Tone::BAR } else { Tone::CARD });
    let border = match tone {
        CardTone::Info => palette.accent(),
        CardTone::Warning => palette.warning().gamma_multiply(0.55),
    };
    let corner = if nested {
        radius::CONTROL
    } else {
        radius::CARD
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1., border))
        .corner_radius(corner)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(space::XS, space::XS);
            add_contents(ui);
        });
}

/// A compact action button for status cards, sharing [`design::size::CONTROL`]
/// height across primary and secondary actions.
fn card_button(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let palette = crate::app::ui::theme::palette(ui.ctx());
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = design::button::COMPACT;
        ui.spacing_mut().interact_size.y = design::size::CONTROL;
        let text = if primary {
            egui::RichText::new(label)
                .size(text::SMALL)
                .color(palette.on_accent())
        } else {
            egui::RichText::new(label).size(text::SMALL)
        };
        let mut button = egui::Button::new(text).min_size(egui::vec2(0., design::size::CONTROL));
        if primary {
            button = button.fill(palette.accent());
        }
        ui.add(button)
    })
    .inner
}

/// The tiles as the drawer shows them: Subject and Background across the top
/// row, then Object and Sky, then the others as their extensions list them.
pub(super) fn ordered(mut tiles: Vec<(Offer, Option<String>)>) -> Vec<(Offer, Option<String>)> {
    tiles.sort_by_key(|(offer, _)| match offer.feature() {
        Some(Feature::Subject) => 0,
        Some(Feature::Background) => 1,
        Some(Feature::Object) => 2,
        Some(Feature::Sky) => 3,
        None => 4,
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
        Feature::Object => {
            // A pointer, as Object is what you point at: its head and its
            // tail, each convex, about the frame's centre.
            let s = glyph * 0.78;
            let at = |x: f32, y: f32| c + egui::vec2((x - 3.3) * s, (y - 5.9) * s);
            painter.add(egui::Shape::convex_polygon(
                vec![at(0., 0.), at(7.2, 7.2), at(0., 10.)],
                ink,
                egui::Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(2.4, 7.6), at(4.3, 6.9), at(6.4, 11.2), at(4.5, 11.9)],
                ink,
                egui::Stroke::NONE,
            ));
        }
    }
}

/// The visible photo region inside `rect`, mapped to normalised `[0, 1]²`
/// image-frame coordinates through `to_image`.
fn visible_image_rect(
    rect: egui::Rect,
    to_image: &dyn Fn(egui::Pos2) -> [f32; 2],
) -> Option<[f32; 4]> {
    if !rect.is_positive() {
        return None;
    }
    let corners = [
        to_image(rect.left_top()),
        to_image(rect.right_top()),
        to_image(rect.left_bottom()),
        to_image(rect.right_bottom()),
    ];
    if !corners.iter().all(|c| c[0].is_finite() && c[1].is_finite()) {
        return None;
    }
    let x0 = corners
        .iter()
        .map(|c| c[0])
        .fold(f32::INFINITY, f32::min)
        .clamp(0.0, 1.0);
    let y0 = corners
        .iter()
        .map(|c| c[1])
        .fold(f32::INFINITY, f32::min)
        .clamp(0.0, 1.0);
    let x1 = corners
        .iter()
        .map(|c| c[0])
        .fold(f32::NEG_INFINITY, f32::max)
        .clamp(0.0, 1.0);
    let y1 = corners
        .iter()
        .map(|c| c[1])
        .fold(f32::NEG_INFINITY, f32::max)
        .clamp(0.0, 1.0);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

/// Small `+` (Select) or red `−` (Deselect) badge drawn beside the arrow
/// cursor over the photo so the active mode is clear without a crosshair.
fn draw_cursor_mode_badge(painter: &egui::Painter, pointer: egui::Pos2, deselect: bool) {
    let at = pointer + egui::vec2(13., 15.);
    let half_h = egui::vec2(3.5, 0.);
    let halo = egui::Stroke::new(3.5, egui::Color32::from_black_alpha(180));
    let fg = egui::Stroke::new(
        1.5,
        if deselect {
            egui::Color32::from_rgb(230, 90, 80)
        } else {
            egui::Color32::from_gray(240)
        },
    );
    if !deselect {
        let half_v = egui::vec2(0., 3.5);
        painter.line_segment([at - half_v, at + half_v], halo);
    }
    painter.line_segment([at - half_h, at + half_h], halo);
    if !deselect {
        let half_v = egui::vec2(0., 3.5);
        painter.line_segment([at - half_v, at + half_v], fg);
    }
    painter.line_segment([at - half_h, at + half_h], fg);
}

/// What the user did in the floating Object scope / Refine Edge popup this frame.
#[derive(Default)]
pub(super) struct PopupOutcome {
    pub(super) chosen_candidate: Option<u8>,
    pub(super) commit_edge: Option<MaskEdge>,
    pub(super) over_popup: bool,
}

/// Floating candidate scope & Refine Edge pill anchored underneath the last
/// picked Object mask while the pointer hovers near the mask or the pill (or
/// while the Refine Edge popover is open).
pub(super) fn draw_scope_popup(
    ui: &egui::Ui,
    clip: egui::Rect,
    last: &mut LastPick,
    to_screen: &dyn Fn([f32; 2]) -> egui::Pos2,
) -> PopupOutcome {
    if !clip.is_positive() {
        return PopupOutcome::default();
    }
    let show_scopes = last.candidates > 1;
    let corners = [
        to_screen([last.bounds[0], last.bounds[1]]),
        to_screen([last.bounds[2], last.bounds[1]]),
        to_screen([last.bounds[0], last.bounds[3]]),
        to_screen([last.bounds[2], last.bounds[3]]),
    ];
    let mask_rect = egui::Rect::from_points(&corners);
    let btn = design::size::MENU;
    let gap = space::XXS;
    let pad = space::XS;
    let divider_w = if show_scopes { 1. + 2. * gap } else { 0. };
    let scope_w = if show_scopes {
        f32::from(last.candidates) * btn + f32::from(last.candidates - 1) * gap
    } else {
        0.
    };
    let pill_w = scope_w + divider_w + btn + 2. * pad;
    let pill_h = btn + 2. * pad;
    let margin = space::S;
    let max_x = (clip.right() - pill_w - margin).max(clip.left() + margin);
    let max_y = (clip.bottom() - pill_h - margin).max(clip.top() + margin);
    let pill_min = egui::pos2(
        (mask_rect.center().x - pill_w * 0.5).clamp(clip.left() + margin, max_x),
        (mask_rect.bottom() + 10.).clamp(clip.top() + margin, max_y),
    );
    let pill_rect = egui::Rect::from_min_size(pill_min, egui::vec2(pill_w, pill_h));

    let pointer = ui.ctx().pointer_hover_pos();
    let near = last.edge_open
        || pointer.is_some_and(|pos| {
            mask_rect.expand(48.).contains(pos) || pill_rect.expand(18.).contains(pos)
        });
    if !near {
        return PopupOutcome::default();
    }

    let palette = crate::app::ui::theme::palette(ui.ctx());
    let mut outcome = PopupOutcome::default();
    let popup_frame = |inner_margin: egui::Margin| {
        egui::Frame::NONE
            .fill(palette.tone(Tone::PANEL).gamma_multiply(0.95))
            .stroke(egui::Stroke::new(1., palette.tone(Tone::OUTLINE)))
            .corner_radius(radius::CARD)
            .inner_margin(inner_margin)
            .shadow(egui::epaint::Shadow {
                offset: [0, 3],
                blur: 10,
                spread: 0,
                color: egui::Color32::from_black_alpha(110),
            })
    };

    let area_resp = egui::Area::new(egui::Id::new("object-scope-popup"))
        .order(egui::Order::Foreground)
        .fixed_pos(pill_min)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            popup_frame(design::margin_same(pad)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    if show_scopes {
                        let current = last.candidate.unwrap_or(0);
                        for i in 0..last.candidates {
                            let active = i == current;
                            let (rect, resp) =
                                ui.allocate_exact_size(egui::vec2(btn, btn), egui::Sense::click());
                            let hot = resp.hovered();
                            let fill = if active {
                                palette.tone(Tone::OUTLINE)
                            } else if hot {
                                palette.tone(Tone::FIELD)
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            if fill != egui::Color32::TRANSPARENT {
                                ui.painter().rect_filled(rect, radius::CONTROL, fill);
                            }
                            let ink = palette.tone(if active || hot {
                                Tone::BRIGHT
                            } else {
                                Tone::SOFT
                            });
                            draw_scope_icon(ui.painter(), rect.center(), i, last.candidates, ink);
                            let tip = if i == 0 {
                                "Tightest selection"
                            } else if i + 1 == last.candidates {
                                "Broadest selection"
                            } else {
                                "Medium selection"
                            };
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    active,
                                    tip,
                                )
                            });
                            let resp = resp
                                .on_hover_text(tip)
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() && !active {
                                outcome.chosen_candidate = Some(i);
                            }
                        }
                        let (div_rect, _) =
                            ui.allocate_exact_size(egui::vec2(1., btn), egui::Sense::hover());
                        ui.painter().line_segment(
                            [
                                egui::pos2(div_rect.center().x, div_rect.top() + 4.),
                                egui::pos2(div_rect.center().x, div_rect.bottom() - 4.),
                            ],
                            egui::Stroke::new(1., palette.tone(Tone::OUTLINE)),
                        );
                    }
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(btn, btn), egui::Sense::click());
                    let hot = resp.hovered();
                    let active = last.edge_open;
                    let fill = if active {
                        palette.tone(Tone::OUTLINE)
                    } else if hot {
                        palette.tone(Tone::FIELD)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    if fill != egui::Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, radius::CONTROL, fill);
                    }
                    let ink = palette.tone(if active || hot {
                        Tone::BRIGHT
                    } else {
                        Tone::SOFT
                    });
                    draw_refine_edge_icon(
                        ui.painter(),
                        rect.center(),
                        ink,
                        (!last.edge.is_default()).then(|| palette.accent()),
                    );
                    let tip = if active {
                        "Hide edge refinement"
                    } else {
                        "Refine edge"
                    };
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            active,
                            "Refine edge",
                        )
                    });
                    let resp = resp
                        .on_hover_text(tip)
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        last.edge_open = !last.edge_open;
                    }
                });
            });
        });

    let mut over = pointer.is_some_and(|pos| area_resp.response.rect.contains(pos))
        || outcome.chosen_candidate.is_some();

    if last.edge_open {
        let panel_w = 224.;
        let popover_id = egui::Id::new("object-edge-popover");
        let panel_h = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(popover_id))
            .unwrap_or(180.);
        let panel_pos = place_edge_popover(
            clip,
            mask_rect,
            pill_rect,
            egui::vec2(panel_w, panel_h),
            margin,
        );
        let mut mode_changed = false;
        let mut reset_clicked = false;
        let popover_resp = egui::Area::new(popover_id)
            .order(egui::Order::Foreground)
            .fixed_pos(panel_pos)
            .interactable(true)
            .show(ui.ctx(), |ui| {
                popup_frame(design::margin_same(space::M)).show(ui, |ui| {
                    ui.set_width(panel_w - 2. * space::M);
                    ui.spacing_mut().item_spacing = egui::vec2(space::XS, space::S);
                    ui.horizontal(|ui| {
                        ui.set_height(18.);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !last.edge.is_default() {
                                let reset = ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("Reset")
                                                .size(text::MICRO)
                                                .color(palette.tone(Tone::SOFT)),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Reset edge refinement to defaults")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if reset.clicked() {
                                    last.edge = MaskEdge::default();
                                    reset_clicked = true;
                                }
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new("Refine Edge")
                                            .strong()
                                            .size(text::SMALL)
                                            .color(palette.tone(Tone::BRIGHT)),
                                    );
                                },
                            );
                        });
                    });
                    if crate::app::ui::widgets::segmented(
                        ui,
                        &mut last.edge.mode,
                        &[(MaskEdgeMode::Soft, "Soft"), (MaskEdgeMode::Crisp, "Crisp")],
                        ui.available_width(),
                    ) {
                        mode_changed = true;
                    }
                    let _no_peek = crate::app::ui::widgets::PeekScope::forbid(ui);
                    let mut step = crate::app::develop::step_name::StepName::default();
                    let percent = Some((100., 0));
                    crate::app::ui::widgets::slider_with(
                        ui,
                        &mut step,
                        "Expand / Contract",
                        &mut last.edge.shift,
                        -1.0..=1.0,
                        0.0,
                        percent,
                        None,
                    );
                    crate::app::ui::widgets::slider_with(
                        ui,
                        &mut step,
                        "Feather Edge",
                        &mut last.edge.feather,
                        0.0..=1.0,
                        0.0,
                        percent,
                        None,
                    );
                });
            });
        ui.ctx()
            .data_mut(|d| d.insert_temp(popover_id, popover_resp.response.rect.height()));
        let primary_down = ui.ctx().input(|i| i.pointer.primary_down());
        let popover_hovered = pointer.is_some_and(|pos| popover_resp.response.rect.contains(pos));
        if popover_hovered || (primary_down && ui.ctx().dragged_id().is_some()) {
            over = true;
        }
        if (mode_changed || reset_clicked || !primary_down) && last.edge != last.asked_edge {
            outcome.commit_edge = Some(last.edge);
        }
    }

    outcome.over_popup = over;
    outcome
}

/// Chooses a position inside `clip` for the Refine Edge popover that avoids
/// covering `mask_rect` (and `pill_rect`): prefers below the pill, then beside
/// the mask (right, then left), then above the mask, falling back to whichever
/// clamped placement overlaps the mask the least.
pub(super) fn place_edge_popover(
    clip: egui::Rect,
    mask_rect: egui::Rect,
    pill_rect: egui::Rect,
    panel_size: egui::Vec2,
    margin: f32,
) -> egui::Pos2 {
    let gap = space::XS;
    let min_x = clip.left() + margin;
    let max_x = (clip.right() - panel_size.x - margin).max(min_x);
    let min_y = clip.top() + margin;
    let max_y = (clip.bottom() - panel_size.y - margin).max(min_y);
    let clamp = |x: f32, y: f32| egui::pos2(x.clamp(min_x, max_x), y.clamp(min_y, max_y));
    let overlap_area = |a: egui::Rect, b: egui::Rect| -> f32 {
        let i = a.intersect(b);
        if i.is_positive() { i.area() } else { 0. }
    };

    let side_y = pill_rect.bottom() - panel_size.y;
    let candidates = [
        // Below the pill, centered under it.
        clamp(
            pill_rect.center().x - panel_size.x * 0.5,
            pill_rect.bottom() + gap,
        ),
        // Right of the mask and pill.
        clamp(mask_rect.right().max(pill_rect.right()) + gap, side_y),
        // Left of the mask and pill.
        clamp(
            mask_rect.left().min(pill_rect.left()) - gap - panel_size.x,
            side_y,
        ),
        // Above the mask, centered over the pill.
        clamp(
            pill_rect.center().x - panel_size.x * 0.5,
            mask_rect.top().min(pill_rect.top()) - gap - panel_size.y,
        ),
        // Right of the pill (if the mask is wide on the right, still avoid the pill).
        clamp(pill_rect.right() + gap, side_y),
        // Left of the pill.
        clamp(pill_rect.left() - gap - panel_size.x, side_y),
    ];

    candidates
        .into_iter()
        .enumerate()
        .min_by(|&(ai, a), &(bi, b)| {
            let ra = egui::Rect::from_min_size(a, panel_size);
            let rb = egui::Rect::from_min_size(b, panel_size);
            let pa = overlap_area(ra, pill_rect) > 1.;
            let pb = overlap_area(rb, pill_rect) > 1.;
            let ma = overlap_area(ra, mask_rect);
            let mb = overlap_area(rb, mask_rect);
            pa.cmp(&pb)
                .then_with(|| ma.total_cmp(&mb))
                .then_with(|| ai.cmp(&bi))
        })
        .map_or(candidates[0], |(_, p)| p)
}

/// Two-track mini sliders icon for the Refine Edge toggle button, with an
/// optional accent dot in the upper-right when non-default edge settings are active.
fn draw_refine_edge_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    ink: egui::Color32,
    dot: Option<egui::Color32>,
) {
    let stroke = egui::Stroke::new(1.4, ink);
    let half_w = 6.;
    let top_y = center.y - 3.;
    let bot_y = center.y + 3.;
    let top_knob_x = center.x - 2.;
    let bot_knob_x = center.x + 2.;
    let knob_r = 2.1;

    painter.line_segment(
        [
            egui::pos2(center.x - half_w, top_y),
            egui::pos2(top_knob_x - knob_r, top_y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(top_knob_x + knob_r, top_y),
            egui::pos2(center.x + half_w, top_y),
        ],
        stroke,
    );
    painter.circle_stroke(egui::pos2(top_knob_x, top_y), knob_r, stroke);

    painter.line_segment(
        [
            egui::pos2(center.x - half_w, bot_y),
            egui::pos2(bot_knob_x - knob_r, bot_y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(bot_knob_x + knob_r, bot_y),
            egui::pos2(center.x + half_w, bot_y),
        ],
        stroke,
    );
    painter.circle_stroke(egui::pos2(bot_knob_x, bot_y), knob_r, stroke);

    if let Some(accent) = dot {
        painter.circle_filled(egui::pos2(center.x + 6.5, center.y - 6.5), 2.2, accent);
    }
}

/// Filled container icon for candidate `level` of `total` (tightest to
/// broadest): a solid rounded square inside a soft, unstroked outer container
/// tile so containment reads cleanly without competing outlines.
fn draw_scope_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    level: u8,
    total: u8,
    ink: egui::Color32,
) {
    let outer = 14.;
    let outer_radius = 2.5;
    let steps = total.saturating_sub(1).max(1);
    let t = f32::from(level) / f32::from(steps);
    let min_size = if total <= 2 { 6. } else { 5. };
    let size = min_size + (outer - min_size) * t;
    let corner = 1. + (outer_radius - 1.) * t;

    if level + 1 < total {
        let outer_rect = egui::Rect::from_center_size(center, egui::vec2(outer, outer));
        painter.rect_filled(outer_rect, outer_radius, ink.gamma_multiply(0.18));
    }

    let rect = egui::Rect::from_center_size(center, egui::vec2(size, size));
    painter.rect_filled(rect, corner, ink);
}
