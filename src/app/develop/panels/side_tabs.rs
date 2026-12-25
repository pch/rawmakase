//! Develop's right-edge rail and Presets / Looks / History views inside the
//! single right panel. A slim rail at the window's right edge switches the
//! single right panel 1:1 between Edit sliders, the tool drawers (Crop, Remove,
//! Red Eye, Masking and extensions), and the Presets, Looks, and History tabs,
//! with the Histogram pinned above all of them.
use crate::app::Editor;
use crate::app::develop::panels::inspector::{DRAWER_TOOLS, has_drawer, tool_icon};
use crate::app::develop::state::Tool;
use crate::app::shell::panels::{DevelopTab, PanelChange, WorkspacePanel};
use crate::app::ui::design::{Tone, inset, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{SectionGroup, SectionSide};
use eframe::egui::{self, Pos2, Rect, Sense, Stroke, Vec2};

/// The rail's width.
const RAIL_WIDTH: f32 = 36.;

/// The tabs, top to bottom on the rail.
const TABS: [(DevelopTab, Icon, &str); 3] = [
    (DevelopTab::Presets, Icon::Presets, "Presets"),
    (DevelopTab::Looks, Icon::Looks, "Looks"),
    (DevelopTab::History, Icon::History, "History"),
];

/// What a click on the rail asked for.
enum TabClick {
    /// Show this tab inside the right panel (closing any open tool drawer).
    Open(DevelopTab),
    /// Close the open tab, returning to Edit sliders (or folding if Edit is folded).
    Fold,
    /// Show Edit sliders (closing any open tool drawer or tab), or fold them if
    /// Edit sliders are already showing.
    Edit,
    /// Open or close this tool, its drawer taking the right panel.
    Tool(Tool),
    /// Open or close this generator's tool, by its provenance.
    Generator(String),
}

/// A rail button's id, fixed so tests can find it.
pub(in crate::app) fn rail_id(tab: DevelopTab) -> egui::Id {
    egui::Id::new(("develop-rail", tab))
}
/// The rail's Edit button's id.
pub(in crate::app) fn edit_id() -> egui::Id {
    egui::Id::new("develop-rail-edit")
}
/// A generator's rail button's id, by its provenance.
pub(in crate::app) fn generator_id(provenance: &str) -> egui::Id {
    egui::Id::new(("develop-rail-generator", provenance))
}
/// A tool's rail button's id.
pub(in crate::app) fn tool_id(tool: Tool) -> egui::Id {
    egui::Id::new(("develop-rail-tool", format!("{tool:?}")))
}
/// The Presets / Looks / History view container's id, fixed so tests can check
/// whether a tab is drawn inside the right panel.
pub(in crate::app) fn tray_id() -> egui::Id {
    egui::Id::new("develop-tray")
}

impl Editor {
    /// The rail, drawn first so it takes the window's right edge, outside the
    /// single right panel. The right panel's toggle (F8) hides the rail and the
    /// right panel together; the rail switches the single right panel 1:1
    /// between Edit, tools, and Presets / Looks / History.
    /// Returns whether a Presets / Looks / History tab should be drawn.
    pub(in crate::app) fn develop_rail_edge(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.panel_shown(WorkspacePanel::Right) {
            return false;
        }
        let click = self.develop_rail(ui, self.develop_tabs_open());
        match click {
            Some(TabClick::Open(tab)) => {
                if has_drawer(self.view.tool()) {
                    self.view.toggle(self.view.tool());
                }
                self.set_develop_tab(tab);
                self.open_develop_tabs();
            }
            Some(TabClick::Fold) => {
                self.fold_develop_tabs();
            }
            Some(TabClick::Edit) => {
                if has_drawer(self.view.tool()) {
                    self.view.toggle(self.view.tool());
                    self.fold_develop_tabs();
                    if !self.panel_shown(WorkspacePanel::Adjustments) {
                        self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                    }
                } else if self.panel_shown(WorkspacePanel::Presets) {
                    self.fold_develop_tabs();
                    if !self.panel_shown(WorkspacePanel::Adjustments) {
                        self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                    }
                } else {
                    self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                }
            }
            Some(TabClick::Tool(tool)) => {
                if self.view.tool() != tool {
                    self.fold_develop_tabs();
                }
                self.view.toggle(tool);
            }
            Some(TabClick::Generator(provenance)) => {
                let already = self
                    .open_rail_generator()
                    .is_some_and(|o| o.provenance == provenance);
                if !already {
                    self.fold_develop_tabs();
                }
                self.toggle_generator(&provenance);
            }
            None => {}
        }
        self.develop_tabs_open()
    }
    /// Whether the adjustments (or an open tool's drawer) are eligible to show
    /// inside the right panel when no tab is taking its place.
    pub(in crate::app) fn develop_adjustments_shown(&self) -> bool {
        self.panel_shown(WorkspacePanel::Adjustments) || has_drawer(self.view.tool())
    }
    /// Whether Develop's Presets / Looks / History tab shows, for the keyboard
    /// shortcut pins and tests.
    #[cfg(all(test, not(target_os = "windows")))]
    pub(in crate::app) fn develop_tabs_shown(&self) -> bool {
        self.develop_tabs_open()
    }
    /// Whether Presets / Looks / History currently occupies the right panel:
    /// visible under the shown right panel and not displaced by a tool drawer.
    fn develop_tabs_open(&self) -> bool {
        self.panel_shown(WorkspacePanel::Right)
            && self.panel_shown(WorkspacePanel::Presets)
            && !has_drawer(self.view.tool())
    }
    /// Opens the Presets / Looks / History tab inside the right panel (showing
    /// the right panel if hidden and closing any open tool drawer); false if
    /// the layout could not be saved.
    pub(in crate::app) fn open_develop_tabs(&mut self) -> bool {
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        if !self.panel_shown(WorkspacePanel::Right)
            && !self.change_panels(PanelChange::Toggle(WorkspacePanel::Right))
        {
            return false;
        }
        self.panel_shown(WorkspacePanel::Presets)
            || self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Closes the Presets / Looks / History tab, returning to Edit sliders if
    /// they are open; false if the layout could not be saved.
    pub(in crate::app) fn fold_develop_tabs(&mut self) -> bool {
        if !self.panel_shown(WorkspacePanel::Presets) {
            return true;
        }
        self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Switches the right panel directly to Edit sliders (closing any open tool
    /// drawer or Presets / Looks / History tab and unfolding Adjustments).
    pub(in crate::app) fn show_develop_edit(&mut self) {
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        self.fold_develop_tabs();
        if !self.panel_shown(WorkspacePanel::Adjustments) {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
        }
    }
    /// Toggles the Presets / Looks / History tab inside the right panel, for
    /// `panels:presets` and Shift+F8. False if the layout could not be saved.
    pub(in crate::app) fn toggle_develop_tabs(&mut self) -> bool {
        if self.develop_tabs_open() {
            self.fold_develop_tabs()
        } else {
            self.open_develop_tabs()
        }
    }
    /// Basic's Browse looks: opens the Looks tab on the photo's look, or folds
    /// it back to Edit sliders when Looks is already showing.
    pub(in crate::app) fn toggle_browse_looks(&mut self) {
        if self.develop_tabs_open() && self.core.panels.develop_tab == DevelopTab::Looks {
            // Folding refuses only for a Library draft, which Develop has none of.
            self.fold_develop_tabs();
        } else {
            self.browse_looks();
        }
    }
    /// Ends hover previews or pending snapshot renames for any tab not drawn
    /// this frame.
    pub(in crate::app) fn cleanup_hidden_develop_tabs(&mut self, open: bool) {
        let drawn = open.then_some(self.core.panels.develop_tab);
        if drawn != Some(DevelopTab::Presets) && self.core.presets.hover.is_some() {
            self.end_preset_hover();
        }
        if drawn != Some(DevelopTab::Looks) && self.core.looks.hover.is_some() {
            self.end_look_hover();
        }
        if drawn != Some(DevelopTab::History) {
            self.commit_snapshot_rename();
        }
    }
    /// Standalone wrapper kept for unit tests that drive the tab view directly
    /// without the full workspace frame.
    #[cfg(test)]
    pub(in crate::app) fn develop_tab_panel(&mut self, ui: &mut egui::Ui, open: bool) {
        self.cleanup_hidden_develop_tabs(open);
        if open {
            let fill = theme::palette(ui.ctx()).tone(Tone::WINDOW);
            egui::Panel::right("presets")
                .default_size(crate::app::shell::workspace::ADJUSTMENTS_DEFAULT)
                .min_size(crate::app::shell::workspace::PRESETS_MIN)
                .max_size(400.)
                .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
                .show(ui, |ui| self.develop_tray_pane(ui));
        }
    }
    /// Draws the active Presets, Looks, or History view inside the right panel
    /// below the pinned Histogram.
    pub(in crate::app) fn develop_tray_pane(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.interact(rect, tray_id(), Sense::hover());
        let _side = SectionSide::enter(ui, SectionGroup::DevelopLeft);
        match self.core.panels.develop_tab {
            DevelopTab::Presets => self.presets_ui(ui),
            DevelopTab::Looks => self.looks_ui(ui),
            DevelopTab::History => self.history_tab(ui),
        }
    }
    fn develop_rail(&mut self, ui: &mut egui::Ui, open: bool) -> Option<TabClick> {
        let palette = theme::palette(ui.ctx());
        let mut click = None;
        let tool = self.view.tool();
        let photo = self.core.document.full().is_some() && !self.view.compare.before_only();
        egui::Panel::right("develop-rail")
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(egui::Frame::new().fill(palette.tone(Tone::WINDOW)))
            .show(ui, |ui| {
                // Taller than the window when many generators are offered:
                // the rail then scrolls, without a bar it is too narrow for.
                let rows = 1 + DRAWER_TOOLS.len() + self.rail_generators().len() + TABS.len();
                let height = 24. + 36. * rows as f32 + 32.;
                egui::ScrollArea::vertical()
                    .id_salt("develop-rail-scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        let top = ui.max_rect();
                        let rail = Rect::from_min_size(
                            top.min,
                            Vec2::new(top.width(), height.max(ui.available_height())),
                        );
                        ui.allocate_rect(rail, Sense::hover());
                        let button =
                    |ui: &mut egui::Ui,
                     y: f32,
                     id: egui::Id,
                     active: bool,
                     enabled: bool,
                     tip: String,
                     paint: &dyn Fn(&egui::Painter, Pos2, egui::Color32)| {
                        let center = Pos2::new(rail.center().x, rail.top() + y);
                        let rect = Rect::from_center_size(center, Vec2::splat(28.));
                        let sense = if enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let response = ui
                            .interact(rect, id, sense)
                            .on_hover_text(tip)
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let hovered = enabled && response.hovered();
                        if active || hovered {
                            let fill =
                                palette.tone(if active { Tone::OUTLINE } else { Tone::RAISED });
                            ui.painter().rect_filled(rect, radius::CARD, fill);
                        }
                        if active {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(rail.right() - 2., rect.top() + 7.),
                                    Vec2::new(2., rect.height() - 14.),
                                ),
                                1.,
                                palette.accent(),
                            );
                        }
                        let tint = palette.tone(match (enabled, active, hovered) {
                            (false, ..) => Tone::OUTLINE_STRONG,
                            (_, true, _) => Tone::BRIGHT,
                            (_, _, true) => Tone::TEXT,
                            _ => Tone::MUTED,
                        });
                        paint(ui.painter(), center, tint);
                        response.clicked()
                    };
                        // Edit and the tools first: strictly one rail button is
                        // active at a time across the whole right panel.
                        let mut y = 24.;
                        let edit = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                            icons::paint_at(p, Icon::Edit, c, 16., tint)
                        };
                        let editing = !has_drawer(tool)
                            && !open
                            && self.panel_shown(WorkspacePanel::Adjustments);
                        let tip = if editing { "Hide Edit" } else { "Show Edit" };
                        if button(ui, y, edit_id(), editing, true, tip.into(), &edit) {
                            click = Some(TabClick::Edit);
                        }
                        y += 36.;
                        let offered = self.rail_tools();
                        for (t, tip, _) in DRAWER_TOOLS {
                            if !offered.contains(&t) {
                                continue;
                            }
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, tool_icon(t), c, 16., tint)
                            };
                            if button(ui, y, tool_id(t), tool == t, photo, tip.to_string(), &paint)
                            {
                                click = Some(TabClick::Tool(t));
                            }
                            y += 36.;
                        }
                        let open_on = self.open_rail_generator().map(|o| o.provenance);
                        for offer in self.rail_generators() {
                            let broken = self.generator_icon_broken(&offer, 16.);
                            let icon = self.generator_icon(&offer).filter(|_| !broken);
                            let paint =
                                |p: &egui::Painter, c: Pos2, tint: egui::Color32| match &icon {
                                    Some(uri) => icons::paint_uri_at(p, uri, c, 16., tint),
                                    None => {
                                        icons::paint_at(p, Icon::Failed, c, 16., palette.warning())
                                    }
                                };
                            let tip = if broken {
                                format!("{} · its icon can't be shown", offer.name)
                            } else {
                                offer.name.clone()
                            };
                            let active = open_on.as_deref() == Some(offer.provenance.as_str());
                            let id = generator_id(&offer.provenance);
                            if button(ui, y, id, active, photo, tip, &paint) {
                                click = Some(TabClick::Generator(offer.provenance));
                            }
                            y += 36.;
                        }
                        let sep_y = rail.top() + y - 9.;
                        ui.painter().line_segment(
                            [
                                Pos2::new(rail.left() + 8., sep_y),
                                Pos2::new(rail.right() - 8., sep_y),
                            ],
                            Stroke::new(space::HAIR, palette.tone(Tone::OUTLINE)),
                        );
                        y += 18.;
                        for (tab, icon, name) in TABS {
                            let active = open && self.core.panels.develop_tab == tab;
                            let tip = if active {
                                format!("Hide {name}")
                            } else {
                                format!("Show {name}")
                            };
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, icon, c, 16., tint)
                            };
                            if button(ui, y, rail_id(tab), active, true, tip, &paint) {
                                click = Some(if active {
                                    TabClick::Fold
                                } else {
                                    TabClick::Open(tab)
                                });
                            }
                            y += 36.;
                        }
                    });
            });
        click
    }
    /// The History tab: the open photo's Snapshots over its History.
    fn history_tab(&mut self, ui: &mut egui::Ui) {
        if self.core.document.metadata.is_none() {
            ui.add_space(space::M);
            ui.horizontal(|ui| {
                ui.add_space(inset::ADJUSTMENT_CONTENT);
                ui.label(
                    egui::RichText::new("Open a photo to see its snapshots and history.")
                        .size(text::SMALL)
                        .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
                );
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt("history-list")
            .max_height(ui.available_height())
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                self.snapshots_section(ui);
                self.history_section(ui);
            });
    }
}
