//! The checklist of setting groups that Sync Scope, Copy Settings and New
//! Develop Preset share: the groups by the inspector's panels
//! ([`SettingGroup::PANELS`]), in two columns, then the Tools apart
//! ([`SettingGroup::TOOLS`]), with Default and Check None for its heading.
//!
//! Every panel is shown open, so the list keeps one size and nothing in it
//! moves as it is used. Unchecked rows are dimmed, so it reads as what's
//! carried and what isn't before a checkbox is read. What holds the list (a
//! popover, a dialog), its title and its actions stay with the caller.
use crate::app::ui::design::{Tone, size, space};
use crate::app::ui::theme;
use crate::model::settings_groups::{
    GroupInclusion, GroupSelection, InspectorSection, SettingGroup,
};
use eframe::egui::{self, Vec2};

/// The width of each of the list's two columns, and the gap between them.
const COLUMN: f32 = 230.;
const GAP: f32 = 28.;
/// How many of [`SettingGroup::PANELS`] the left column holds: Basic to
/// Detail, about as many rows as the rest and the Tools take on the right.
const LEFT_PANELS: usize = 5;

/// The width the list takes.
pub(in crate::app) const WIDTH: f32 = COLUMN * 2. + GAP;

/// Which groups the list offers: every one for photos (Sync, Copy), or those
/// a preset can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum GroupsFor {
    Photos,
    Preset,
}

impl GroupsFor {
    /// Whether the list offers `group`. A preset never carries one photo's
    /// Upright correction: it names the mode only. Nor AI Denoise, a negative
    /// conversion or infrared dust removal, which Lightroom has no setting for
    /// and an XMP preset can't hold.
    pub(in crate::app) fn offers(self, group: SettingGroup) -> bool {
        self == GroupsFor::Photos
            || !matches!(
                group,
                SettingGroup::UprightTransforms
                    | SettingGroup::AiDenoise
                    | SettingGroup::NegativeConversion
                    | SettingGroup::InfraredDustRemoval
            )
    }
}

/// The list's heading: `title` on the left, on the middle of Default and Check
/// None at the right.
pub(in crate::app) fn heading(
    ui: &mut egui::Ui,
    title: egui::RichText,
    groups: &mut GroupSelection,
    default: GroupSelection,
    default_hover: &str,
    offered: GroupsFor,
) {
    let row = Vec2::new(
        ui.available_width(),
        ui.text_style_height(&egui::TextStyle::Button) + 2. * ui.spacing().button_padding.y,
    );
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        ui.label(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            reset_buttons(ui, groups, default, default_hover, offered);
        });
    });
}

/// Default and Check None, right to left, the size of a plain button. Default sets `default` and Check None clears every group;
/// each is off while it would change nothing the list shows. There's no Check
/// All: it would check the Tools, which belong to their photo; their own
/// checkbox does that when it's meant.
fn reset_buttons(
    ui: &mut egui::Ui,
    groups: &mut GroupSelection,
    default: GroupSelection,
    default_hover: &str,
    offered: GroupsFor,
) {
    if ui
        .add_enabled(
            any_checked(groups, offered),
            egui::Button::new("Check None"),
        )
        .clicked()
    {
        *groups = GroupSelection::none();
    }
    let is_default = SettingGroup::ALL
        .iter()
        .filter(|g| offered.offers(**g))
        .all(|g| groups.contains(*g) == default.contains(*g));
    if ui
        .add_enabled(!is_default, egui::Button::new("Default"))
        .on_hover_text(default_hover)
        .clicked()
    {
        *groups = default;
    }
}

/// Whether any group the list offers is checked.
pub(in crate::app) fn any_checked(groups: &GroupSelection, offered: GroupsFor) -> bool {
    SettingGroup::ALL
        .iter()
        .any(|g| offered.offers(*g) && groups.contains(*g))
}

/// The list, at most `height` tall: Basic to Detail on the left, the rest and
/// then the Tools, set apart, on the right. It scrolls when there isn't room,
/// and fades at the bottom into `fill`, the background of what holds it,
/// while there's more below.
pub(in crate::app) fn show(
    ui: &mut egui::Ui,
    groups: &mut GroupSelection,
    height: f32,
    offered: GroupsFor,
    fill: egui::Color32,
) {
    let (left, right) = SettingGroup::PANELS.split_at(LEFT_PANELS);
    let output = egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (column, tools) in [(left, false), (right, true)] {
                    ui.allocate_ui(Vec2::new(COLUMN, 0.), |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(COLUMN);
                            ui.spacing_mut().item_spacing.y = 0.;
                            for section in column {
                                section_rows(ui, section, groups, offered);
                            }
                            if tools {
                                ui.add_space(space::S);
                                ui.separator();
                                ui.add_space(space::S);
                                section_rows(ui, &SettingGroup::TOOLS, groups, offered);
                            }
                        });
                    });
                }
            });
        });
    let below = output.content_size.y - output.state.offset.y - output.inner_rect.height();
    if below > 1. {
        fade_bottom(ui, output.inner_rect, fill);
    }
}

/// A section: its own row, then, when it offers several settings, a row for
/// each, their checkboxes under its name, in runs parted as its subheadings
/// part them in the inspector. A section offering none is left out.
fn section_rows(
    ui: &mut egui::Ui,
    section: &InspectorSection,
    groups: &mut GroupSelection,
    offered: GroupsFor,
) {
    let all: Vec<SettingGroup> = section.groups().filter(|g| offered.offers(*g)).collect();
    if all.is_empty() {
        return;
    }
    let name_inset = check_row(ui, 0., section.title, &all, Tone::STRONG, groups);
    if all.len() > 1 {
        let mut first = true;
        for run in section.runs {
            let run: Vec<SettingGroup> =
                run.iter().copied().filter(|g| offered.offers(*g)).collect();
            if run.is_empty() {
                continue;
            }
            if !first {
                ui.add_space(space::XS);
            }
            first = false;
            for group in run {
                check_row(ui, name_inset, group.label(), &[group], Tone::TEXT, groups);
            }
        }
    }
    ui.add_space(space::S);
}

/// One row: a checkbox `inset` from the left, which checks or clears all of
/// `of`, and its name, which does the same when clicked. The name is in `tone`
/// while any of `of` is checked and dimmed while none is. Returns how far the
/// name is from the row's left edge, less the space a checkbox leaves before
/// its box, for the rows under it to put their boxes under the name.
///
/// The checkbox has no label of its own: egui's labelled checkbox insets its
/// box, which would put the settings' boxes a few points off their panel's
/// name.
fn check_row(
    ui: &mut egui::Ui,
    inset: f32,
    name: &str,
    of: &[SettingGroup],
    tone: Tone,
    groups: &mut GroupSelection,
) -> f32 {
    let palette = theme::palette(ui.ctx());
    let chosen = of.iter().filter(|g| groups.contains(**g)).count();
    let mut checked = chosen == of.len();
    let partly = chosen > 0 && !checked;
    let left = ui.cursor().left();
    let mut name_inset = 0.;
    ui.horizontal(|ui| {
        ui.set_min_height(size::ROW);
        // Gaps are spelt out, so the rows under this one can put their boxes
        // exactly under its name.
        ui.spacing_mut().item_spacing.x = 0.;
        ui.add_space(inset);
        let enabled = ui.is_enabled();
        let checkbox = ui.add(egui::Checkbox::without_text(&mut checked).indeterminate(partly));
        checkbox.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, name)
        });
        ui.add_space(ui.spacing().icon_spacing);
        let (rect, label) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), size::ROW),
            egui::Sense::click(),
        );
        // A checkbox without a label draws its box in the middle of its rect.
        let drawn = checkbox.rect.center().x - ui.spacing().icon_width / 2.;
        name_inset = rect.left() - left - (drawn - checkbox.rect.left());
        let label = label.on_hover_cursor(egui::CursorIcon::PointingHand);
        let set = if label.clicked() {
            Some(chosen != of.len())
        } else {
            checkbox.changed().then_some(checked)
        };
        if let Some(on) = set {
            let inclusion = if on {
                GroupInclusion::Included
            } else {
                GroupInclusion::Excluded
            };
            for group in of {
                groups.set(*group, inclusion);
            }
        }
        let any = of.iter().any(|g| groups.contains(*g));
        let tone = if label.hovered() {
            Tone::STRONG
        } else if any {
            tone
        } else {
            Tone::MUTED
        };
        let painter = ui.painter_at(rect);
        let body = egui::TextStyle::Body.resolve(ui.style());
        let galley = painter.layout_no_wrap(name.to_string(), body, palette.tone(tone));
        let at = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.);
        painter.galley(at, galley, palette.tone(tone));
    });
    name_inset
}

/// Shades the bottom of the list into `fill`, to show it scrolls on.
fn fade_bottom(ui: &egui::Ui, list: egui::Rect, fill: egui::Color32) {
    let band = egui::Rect::from_min_max(
        egui::pos2(list.left(), list.bottom() - space::XXL),
        list.right_bottom(),
    );
    let mut mesh = egui::Mesh::default();
    let clear = fill.gamma_multiply(0.);
    mesh.colored_vertex(band.left_top(), clear);
    mesh.colored_vertex(band.right_top(), clear);
    mesh.colored_vertex(band.left_bottom(), fill);
    mesh.colored_vertex(band.right_bottom(), fill);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}
