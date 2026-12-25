//! The checklist of setting groups that Sync Scope, Copy Settings and New
//! Develop Preset share: the groups by the inspector's panels
//! ([`SettingGroup::PANELS`]), in two columns, then the Tools apart
//! ([`SettingGroup::TOOLS`]), with Default and Check None for its heading.
//!
//! Every panel is shown open, so the list keeps one size and nothing in it
//! moves as it is used. Unchecked rows are dimmed, so it reads as what's
//! carried and what isn't before a checkbox is read. What holds the list (a
//! popover, a dialog), its title and its actions stay with the caller.
//!
//! Masking is a section of its own ([`SettingGroup::MASKING`]), set apart at
//! the foot of the left column as the Tools are at the right's: its list is
//! the masks of the photo the settings come from ([`MaskRow`]), so one can be
//! left out by name ([`MaskChoice`]). A mask that can't go to another photo
//! shows why, and can't be checked.
//!
//! [`MaskChoice`]: crate::model::settings_groups::MaskChoice
use crate::app::develop::tools::mask_tool::{Kind, kind_icon_colored, kind_of};
use crate::app::ui::design::{Tone, size, space, text};
use crate::app::ui::theme;
use crate::model::masks::MaskGroup;
use crate::model::settings_groups::{
    GroupInclusion, GroupSelection, InspectorSection, SettingGroup,
};
use eframe::egui::{self, Vec2};

/// The width of each of the list's two columns, and the gap between them.
const COLUMN: f32 = 230.;
const GAP: f32 = 28.;
/// How many of [`SettingGroup::PANELS`] the left column holds: Basic to
/// Color, which with Masking under them take about as many rows as Detail to
/// Negative and the Tools on the right.
const LEFT_PANELS: usize = 3;

/// The width the list takes.
pub(in crate::app) const WIDTH: f32 = COLUMN * 2. + GAP;
/// The room a mask's kind icon takes before its name.
const ICON: f32 = 18.;
/// What a mask that can't go to another photo says beside its name.
const STAYS: &str = "Stays on its photo";
/// What Masking says when the photo has no masks.
const NO_MASKS: &str = "No masks on this photo";

/// A mask of the photo the settings come from, as Masking's rows show it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct MaskRow {
    /// The name it shows, by which Sync matches it.
    pub(in crate::app) name: String,
    /// Its first part's kind, for the Masking panel's icon.
    pub(in crate::app) kind: Option<Kind>,
    /// Whether it can go to another photo at all.
    pub(in crate::app) travels: bool,
}

impl MaskRow {
    /// A row for each of `masks`, in order.
    pub(in crate::app) fn of(masks: &[MaskGroup]) -> Vec<Self> {
        let names = crate::model::masks::display_names(masks);
        masks
            .iter()
            .zip(names)
            .map(|(m, name)| Self {
                name,
                kind: m.components.first().map(kind_of),
                travels: crate::model::settings_groups::travels(m),
            })
            .collect()
    }
}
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
                    | SettingGroup::AiUpscale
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

/// The list, at most `height` tall: Basic to Color and then Masking,
/// set apart, on the left; the rest and then the Tools, set apart, on the
/// right.
/// Masking lists `masks`, the source photo's, or none when they aren't known
/// (`None`: a stored photo's, which aren't read). It scrolls when there isn't room,
/// and fades at the bottom into `fill`, the background of what holds it,
/// while there's more below.
pub(in crate::app) fn show(
    ui: &mut egui::Ui,
    groups: &mut GroupSelection,
    masks: Option<&[MaskRow]>,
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
                            ui.add_space(space::S);
                            ui.separator();
                            ui.add_space(space::S);
                            if tools {
                                section_rows(ui, &SettingGroup::TOOLS, groups, offered);
                            } else if offered.offers(SettingGroup::Masking) {
                                masking_rows(ui, groups, masks);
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
/// each, their checkboxes under its name. A titled run is a row of its own
/// under the section, checking or clearing the run, with its settings under
/// its name in turn; untitled runs are parted by a small gap. A section
/// offering none is left out.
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
    let name_inset = group_row(ui, 0., (section.title, &all), Tone::STRONG, &[], groups);
    if all.len() > 1 {
        let mut first = true;
        for run in section.runs {
            let shown: Vec<SettingGroup> = run
                .groups
                .iter()
                .copied()
                .filter(|g| offered.offers(*g))
                .collect();
            if shown.is_empty() {
                continue;
            }
            if !first {
                ui.add_space(space::XS);
            }
            first = false;
            match run.title {
                Some(title) if shown.len() > 1 => {
                    let inset = group_row(ui, name_inset, (title, &shown), Tone::TEXT, &[], groups);
                    setting_rows(ui, inset, &shown, groups);
                }
                _ => setting_rows(ui, name_inset, &shown, groups),
            }
        }
    }
    ui.add_space(space::S);
}

/// A row for each of `shown`, its checkbox `inset` from the left.
fn setting_rows(
    ui: &mut egui::Ui,
    inset: f32,
    shown: &[SettingGroup],
    groups: &mut GroupSelection,
) {
    for group in shown {
        group_row(
            ui,
            inset,
            (group.label(), &[*group]),
            Tone::TEXT,
            &[],
            groups,
        );
    }
}

/// Masking's section: its own row, which takes every mask in or none, and
/// under it the photo's masks, each its own row; or, with none on the photo,
/// a quiet line saying so. Masks that aren't known show no list.
fn masking_rows(ui: &mut egui::Ui, groups: &mut GroupSelection, masks: Option<&[MaskRow]>) {
    let section = &SettingGroup::MASKING;
    let all: Vec<SettingGroup> = section.groups().collect();
    let shown = masks.unwrap_or(&[]);
    let inset = group_row(ui, 0., (section.title, &all), Tone::STRONG, shown, groups);
    match masks {
        Some([]) => {
            let palette = theme::palette(ui.ctx());
            ui.horizontal(|ui| {
                ui.set_min_height(size::ROW);
                ui.add_space(inset + ui.spacing().icon_width + ui.spacing().icon_spacing);
                ui.label(
                    egui::RichText::new(NO_MASKS)
                        .size(text::SMALL)
                        .color(palette.tone(Tone::SECONDARY)),
                );
            });
        }
        Some(masks) => {
            for mask in masks {
                mask_row(ui, inset, mask, masks, groups);
            }
        }
        None => {}
    }
}

/// The masks of `masks` that can go to another photo.
fn travelling(masks: &[MaskRow]) -> impl Iterator<Item = &MaskRow> {
    masks.iter().filter(|m| m.travels)
}

/// A row named `name` checking or clearing all of `of`, as [`check_row`]
/// draws it. Masking, or a section holding it, is partly checked while some
/// of `masks` are left out; checking it takes them all in again.
fn group_row(
    ui: &mut egui::Ui,
    inset: f32,
    (name, of): (&str, &[SettingGroup]),
    tone: Tone,
    masks: &[MaskRow],
    groups: &mut GroupSelection,
) -> f32 {
    let chosen = of.iter().filter(|g| groups.contains(**g)).count();
    // Names left out of other photos' masks stay in the choice, for when
    // the source has such a mask again: only the masks shown count.
    let masks_partly = of.contains(&SettingGroup::Masking)
        && groups.contains(SettingGroup::Masking)
        && travelling(masks).any(|m| !groups.masks().includes(&m.name));
    let state = if chosen == of.len() && !masks_partly {
        Check::On
    } else if chosen > 0 {
        Check::Partly
    } else {
        Check::Off
    };
    let row = Row {
        name,
        kind: None,
        note: None,
        tone,
        state,
        enabled: true,
    };
    let (set, name_inset) = check_row(ui, inset, row);
    if let Some(on) = set {
        let inclusion = if on {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        for group in of {
            groups.set(*group, inclusion);
        }
        if of.contains(&SettingGroup::Masking) {
            // Checked or cleared whole, Masking takes every mask in again.
            *groups.masks_mut() = Default::default();
        }
    }
    name_inset
}

/// A mask's row under Masking: its checkbox leaves it out of Masking or takes
/// it in. Checking one while Masking is off turns Masking on for that mask
/// alone; clearing the last turns Masking off. A mask that can't go to
/// another photo is dimmed, can't be checked, and says why.
fn mask_row(
    ui: &mut egui::Ui,
    inset: f32,
    mask: &MaskRow,
    masks: &[MaskRow],
    groups: &mut GroupSelection,
) {
    let masking = groups.contains(SettingGroup::Masking);
    let on = mask.travels && masking && groups.masks().includes(&mask.name);
    let row = Row {
        name: &mask.name,
        kind: Some(mask.kind),
        note: (!mask.travels).then_some(STAYS),
        tone: Tone::TEXT,
        state: if on { Check::On } else { Check::Off },
        enabled: mask.travels,
    };
    let (set, _) = check_row(ui, inset, row);
    let Some(on) = set else {
        return;
    };
    let choice = groups.masks_mut();
    if !masking {
        // This mask alone.
        for other in travelling(masks) {
            choice.set(&other.name, other.name == mask.name);
        }
        groups.set(SettingGroup::Masking, GroupInclusion::Included);
        return;
    }
    choice.set(&mask.name, on);
    if travelling(masks).all(|m| !groups.masks().includes(&m.name)) {
        groups.set(SettingGroup::Masking, GroupInclusion::Excluded);
        *groups.masks_mut() = Default::default();
    }
}

/// Whether a row's checkbox is checked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    On,
    Partly,
    Off,
}

/// What a row shows.
struct Row<'a> {
    name: &'a str,
    /// A mask's row: its kind's icon, before the name; `Some(None)` keeps the
    /// icon's room for a mask with no parts.
    kind: Option<Option<Kind>>,
    /// Said after the name, quieter.
    note: Option<&'a str>,
    /// The name's tone while the row is checked.
    tone: Tone,
    state: Check,
    enabled: bool,
}

/// One row: a checkbox `inset` from the left and its name, which checks or
/// clears it too when clicked. The name is in the row's tone while it is
/// checked, wholly or partly, and dimmed while it isn't. Returns what a click
/// asked for (checked or not), and how far the name is from the row's left
/// edge, less the space a checkbox leaves before its box, for the rows under
/// it to put their boxes under the name.
///
/// The checkbox has no label of its own: egui's labelled checkbox insets its
/// box, which would put the settings' boxes a few points off their panel's
/// name.
fn check_row(ui: &mut egui::Ui, inset: f32, row: Row<'_>) -> (Option<bool>, f32) {
    let palette = theme::palette(ui.ctx());
    let mut checked = row.state == Check::On;
    let partly = row.state == Check::Partly;
    let left = ui.cursor().left();
    let mut name_inset = 0.;
    let mut set = None;
    ui.horizontal(|ui| {
        ui.set_min_height(size::ROW);
        // Gaps are spelt out, so the rows under this one can put their boxes
        // exactly under its name.
        ui.spacing_mut().item_spacing.x = 0.;
        ui.add_space(inset);
        let enabled = ui.is_enabled() && row.enabled;
        let checkbox = ui.add_enabled(
            enabled,
            egui::Checkbox::without_text(&mut checked).indeterminate(partly),
        );
        let name = row.name;
        checkbox.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, enabled, name);
            // No state is egui's mixed one, as the box draws it.
            info.selected = (!partly).then_some(checked);
            info
        });
        ui.add_space(ui.spacing().icon_spacing);
        let sense = if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let (rect, label) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), size::ROW), sense);
        // A checkbox without a label draws its box in the middle of its rect.
        let drawn = checkbox.rect.center().x - ui.spacing().icon_width / 2.;
        name_inset = rect.left() - left - (drawn - checkbox.rect.left());
        let label = if enabled {
            label.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            label
        };
        set = if label.clicked() {
            Some(row.state != Check::On)
        } else {
            checkbox.changed().then_some(checked)
        };
        let shown = set.unwrap_or(row.state != Check::Off);
        let tone = if !enabled {
            Tone::FAINT
        } else if label.hovered() {
            Tone::STRONG
        } else if shown {
            row.tone
        } else {
            Tone::MUTED
        };
        let painter = ui.painter_at(rect);
        let ink = palette.tone(tone);
        let mut x = rect.left();
        if let Some(kind) = row.kind {
            if let Some(kind) = kind {
                kind_icon_colored(
                    &painter,
                    egui::pos2(x + ICON / 2. - 2., rect.center().y),
                    kind,
                    ink,
                );
            }
            x += ICON;
        }
        let note = row.note.map(|note| {
            painter.layout_no_wrap(
                note.to_string(),
                egui::FontId::proportional(text::SMALL),
                palette.tone(Tone::SECONDARY),
            )
        });
        let room = rect.right() - x - note.as_ref().map_or(0., |n| n.size().x + space::S);
        // One line, cut with an ellipsis: a long mask name mustn't push the
        // rows apart. Cut, it shows whole on hover.
        let mut job = egui::text::LayoutJob::single_section(
            name.to_string(),
            egui::TextFormat::simple(egui::TextStyle::Body.resolve(ui.style()), ink),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.));
        let galley = painter.layout_job(job);
        if galley.elided {
            label.on_hover_text(name);
        }
        let at = egui::pos2(x, rect.center().y - galley.size().y / 2.);
        let width = galley.size().x;
        painter.galley(at, galley, ink);
        if let Some(note) = note {
            let at = egui::pos2(x + width + space::S, rect.center().y - note.size().y / 2.);
            painter.galley(at, note, palette.tone(Tone::SECONDARY));
        }
    });
    (set, name_inset)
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
