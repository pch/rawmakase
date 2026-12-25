//! Develop's right-edge rail and Presets / Looks / History views inside the
//! single right panel. A 44 pt rail at the window's right edge switches the
//! single right panel 1:1 between the five Edit categories (Basic, Color,
//! Detail, Optics, Effects), the tool drawers (Crop, Remove, Red Eye, Masking
//! and extensions), and the Presets, Looks, and History views, with the
//! Histogram pinned above all of them.
use crate::app::Editor;
use crate::app::develop::panels::inspector::{DRAWER_TOOLS, has_drawer, tool_icon};
use crate::app::develop::state::Tool;
use crate::app::shell::panels::{DevelopTab, EditCategory, PanelChange, WorkspacePanel};
use crate::app::ui::design::{Tone, inset, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{SectionGroup, SectionSide};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The rail's width, wide enough for 34×34 pt buttons with 20 pt icons.
const RAIL_WIDTH: f32 = 44.;
/// Size of each square rail button.
const BUTTON_SIZE: f32 = 34.;
/// Size of each icon painted inside a rail button.
const ICON_SIZE: f32 = 20.;
/// Vertical spacing between adjacent rail button centres.
const ROW_PITCH: f32 = 40.;
/// Vertical gap (including the hairline divider) between the three rail groups.
const GROUP_GAP: f32 = 16.;

/// The five Edit adjustment categories, top to bottom on the rail.
const CATEGORIES: [(EditCategory, Icon, &str, &str); 5] = [
    (
        EditCategory::Basic,
        Icon::Edit,
        "Basic",
        "Basic, Tone Curve & Negative",
    ),
    (
        EditCategory::Color,
        Icon::ColorWheels,
        "Color",
        "Color Mixer, Color Grading & Calibration",
    ),
    (
        EditCategory::Detail,
        Icon::DetailTriangle,
        "Detail",
        "Sharpening, Noise Reduction, AI Denoise & AI Upscale",
    ),
    (
        EditCategory::Optics,
        Icon::Aperture,
        "Optics",
        "Lens Corrections & Transform",
    ),
    (
        EditCategory::Effects,
        Icon::Vignette,
        "Effects",
        "Post-Crop Vignetting, Grain & Filters",
    ),
];

/// The tabs, top to bottom in the rail's bottom group.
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
    /// Show this Edit category (closing any open tool drawer or tab), or fold
    /// adjustments when this category is already showing.
    Category(EditCategory),
    /// Open or close this tool, its drawer taking the right panel.
    Tool(Tool),
    /// Open or close this generator's tool, by its provenance.
    Generator(String),
}

/// A rail button's id, fixed so tests can find it.
pub(in crate::app) fn rail_id(tab: DevelopTab) -> egui::Id {
    egui::Id::new(("develop-rail", tab))
}
/// An Edit category's rail button's id.
pub(in crate::app) fn category_id(category: EditCategory) -> egui::Id {
    egui::Id::new(("develop-rail-category", category))
}
/// The rail's primary Edit (Basic) button's id, kept for tests.
#[cfg(test)]
pub(in crate::app) fn edit_id() -> egui::Id {
    category_id(EditCategory::Basic)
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

/// Shortcut label shown in an Edit category's rail tooltip.
fn category_shortcut(index: usize) -> String {
    let digit = index + 1;
    if cfg!(target_os = "macos") {
        format!("⌥{digit}")
    } else {
        format!("Alt+{digit}")
    }
}

/// Accent dot color tuned for legibility on dark and light palettes alike.
pub(in crate::app) fn edited_dot_color(palette: &theme::Palette) -> Color32 {
    palette.edited_dot()
}

impl Editor {
    /// The rail, drawn first so it takes the window's right edge, outside the
    /// single right panel. The right panel's toggle (F8) hides the rail and the
    /// right panel together; the rail switches the single right panel 1:1
    /// between Edit categories, tools, and Presets / Looks / History.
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
            Some(TabClick::Category(category)) => {
                let showing_this = !has_drawer(self.view.tool())
                    && !self.panel_shown(WorkspacePanel::Presets)
                    && self.panel_shown(WorkspacePanel::Adjustments)
                    && self.core.panels.edit_category == category;
                if showing_this {
                    self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                } else {
                    self.show_develop_edit_category(category);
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
    /// Opens the Presets / Looks / History tab inside the right panel (leaving
    /// whole-window mode if active, showing the right panel if hidden, and
    /// closing any open tool drawer); false if the layout could not be saved.
    pub(in crate::app) fn open_develop_tabs(&mut self) -> bool {
        if self.core.chrome.hidden(self.core.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
            // The top bar and left sidebar were laid out before this command;
            // repaint immediately so whole-window chrome returns in full.
            self.core.wake_now();
        }
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Right)
            && !self.change_panels(PanelChange::Toggle(WorkspacePanel::Right))
        {
            return false;
        }
        self.core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Presets)
            || self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Closes the Presets / Looks / History tab, returning to Edit sliders if
    /// they are open; false if the layout could not be saved.
    pub(in crate::app) fn fold_develop_tabs(&mut self) -> bool {
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Presets)
        {
            return true;
        }
        self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Switches the right panel directly to Edit sliders on the active category
    /// (closing any open tool drawer or Presets / Looks / History view and
    /// unfolding the right panel and Adjustments).
    pub(in crate::app) fn show_develop_edit(&mut self) {
        self.show_develop_edit_category(self.core.panels.edit_category);
    }
    /// Switches the right panel directly to Edit sliders on `category`
    /// (idempotent: leaves whole-window mode if active, shows the right panel
    /// if hidden, closes any open tool drawer or Presets / Looks / History
    /// view, unfolds Adjustments, and activates `category`).
    pub(in crate::app) fn show_develop_edit_category(&mut self, category: EditCategory) {
        if self.core.chrome.hidden(self.core.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
            // Repaint immediately so the top bar and left sidebar skipped
            // earlier in this frame return together with the right panel.
            self.core.wake_now();
        }
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Right)
        {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Right));
        }
        self.fold_develop_tabs();
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Adjustments)
        {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
        }
        self.set_edit_category(category);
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
        let dot_color = edited_dot_color(&palette);
        let mut click = None;
        let tool = self.view.tool();
        let photo = self.core.document.full().is_some() && !self.view.compare.before_only();
        let recipe = self.core.document.edit.recipe().clone();
        let defaults = self.core.document.defaults.as_ref().map(|d| &d.recipe);
        let edited_cats: [bool; 5] =
            EditCategory::ALL.map(|cat| defaults.is_some_and(|d| cat.is_edited(&recipe, d)));
        let editing = !has_drawer(tool) && !open && self.panel_shown(WorkspacePanel::Adjustments);
        let active_cat = self.core.panels.edit_category;
        egui::Panel::right("develop-rail")
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(egui::Frame::new().fill(palette.tone(Tone::WINDOW)))
            .show(ui, |ui| {
                // Taller than the window when many generators are offered:
                // the rail then scrolls, without a bar it is too narrow for.
                let offered = self.rail_tools();
                let generators = self.rail_generators();
                let tool_count = DRAWER_TOOLS
                    .iter()
                    .filter(|(t, ..)| offered.contains(t))
                    .count()
                    + generators.len();
                let rows = CATEGORIES.len() + tool_count + TABS.len();
                let height = 27. + ROW_PITCH * rows as f32 + GROUP_GAP * 2. + 16.;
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
                     edited: bool,
                     a11y_name: &str,
                     tip: String,
                     paint: &dyn Fn(&egui::Painter, Pos2, egui::Color32)| {
                        let center = Pos2::new(rail.center().x, rail.top() + y);
                        let rect = Rect::from_center_size(center, Vec2::splat(BUTTON_SIZE));
                        let sense = if enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let response = ui
                            .interact(rect, id, sense)
                            .on_hover_text(tip)
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                enabled,
                                active,
                                a11y_name,
                            )
                        });
                        let hovered = enabled && response.hovered();
                        if active || hovered {
                            let fill =
                                palette.tone(if active { Tone::OUTLINE } else { Tone::RAISED });
                            ui.painter().rect_filled(rect, radius::CARD, fill);
                        }
                        if active {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(rail.right() - 2.5, rect.top() + 7.),
                                    Vec2::new(2.5, rect.height() - 14.),
                                ),
                                1.25,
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
                        if edited {
                            ui.painter().circle_filled(
                                Pos2::new(rect.right() - 4.5, rect.top() + 4.5),
                                2.25,
                                dot_color,
                            );
                        }
                        response.clicked()
                    };
                        let divider = |ui: &egui::Ui, y: f32| {
                            let sep_y = rail.top() + y - ROW_PITCH * 0.5 + GROUP_GAP * 0.5;
                            ui.painter().line_segment(
                                [
                                    Pos2::new(rail.left() + 10., sep_y),
                                    Pos2::new(rail.right() - 10., sep_y),
                                ],
                                Stroke::new(space::HAIR, palette.tone(Tone::OUTLINE_STRONG)),
                            );
                        };
                        // Group 1: the five Edit adjustment categories. Strictly
                        // one rail button is active at a time across the rail.
                        let mut y = 27.;
                        for (index, (cat, icon, name, desc)) in CATEGORIES.into_iter().enumerate() {
                            let active = editing && active_cat == cat;
                            let edited = edited_cats[index];
                            let shortcut = category_shortcut(index);
                            let state = if edited { " (edited)" } else { "" };
                            let tip = if active {
                                format!("Hide {name}{state} · {desc} · {shortcut}")
                            } else {
                                format!("{name}{state} · {desc} · {shortcut}")
                            };
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, icon, c, ICON_SIZE, tint)
                            };
                            if button(
                                ui,
                                y,
                                category_id(cat),
                                active,
                                true,
                                edited,
                                name,
                                tip,
                                &paint,
                            ) {
                                click = Some(TabClick::Category(cat));
                            }
                            y += ROW_PITCH;
                        }
                        // Group 2: interactive canvas tools and extension generators.
                        divider(ui, y);
                        y += GROUP_GAP;
                        for (t, tip, _) in DRAWER_TOOLS {
                            if !offered.contains(&t) {
                                continue;
                            }
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, tool_icon(t), c, ICON_SIZE, tint)
                            };
                            if button(
                                ui,
                                y,
                                tool_id(t),
                                tool == t,
                                photo,
                                false,
                                tip,
                                tip.to_string(),
                                &paint,
                            ) {
                                click = Some(TabClick::Tool(t));
                            }
                            y += ROW_PITCH;
                        }
                        let open_on = self.open_rail_generator().map(|o| o.provenance);
                        for offer in generators {
                            let broken = self.generator_icon_broken(&offer, ICON_SIZE);
                            let icon = self.generator_icon(&offer).filter(|_| !broken);
                            let paint =
                                |p: &egui::Painter, c: Pos2, tint: egui::Color32| match &icon {
                                    Some(uri) => icons::paint_uri_at(p, uri, c, ICON_SIZE, tint),
                                    None => icons::paint_at(
                                        p,
                                        Icon::Failed,
                                        c,
                                        ICON_SIZE,
                                        palette.warning(),
                                    ),
                                };
                            let tip = if broken {
                                format!("{} · its icon can't be shown", offer.name)
                            } else {
                                offer.name.clone()
                            };
                            let active = open_on.as_deref() == Some(offer.provenance.as_str());
                            let id = generator_id(&offer.provenance);
                            if button(ui, y, id, active, photo, false, &offer.name, tip, &paint) {
                                click = Some(TabClick::Generator(offer.provenance));
                            }
                            y += ROW_PITCH;
                        }
                        // Group 3: Presets, Looks and History.
                        divider(ui, y);
                        y += GROUP_GAP;
                        for (tab, icon, name) in TABS {
                            let active = open && self.core.panels.develop_tab == tab;
                            let tip = if active {
                                format!("Hide {name}")
                            } else {
                                format!("Show {name}")
                            };
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, icon, c, ICON_SIZE, tint)
                            };
                            if button(ui, y, rail_id(tab), active, true, false, name, tip, &paint) {
                                click = Some(if active {
                                    TabClick::Fold
                                } else {
                                    TabClick::Open(tab)
                                });
                            }
                            y += ROW_PITCH;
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
