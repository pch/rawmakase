use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{self, Tone, button, inset, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::develop::effects::EffectsRendering;
use crate::model::panels::PanelState;
use crate::model::params::{self, LocalParameterId, ParameterId, format_value};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

pub(in crate::app) fn toolbar_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(12., 32.), Sense::hover());
    ui.painter().line_segment(
        [
            rect.center_top() + Vec2::new(0., 6.),
            rect.center_bottom() - Vec2::new(0., 6.),
        ],
        Stroke::new(1., theme::palette(ui.ctx()).tone(Tone::OUTLINE)),
    );
}
pub(in crate::app) fn toolbar_action(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    selected: bool,
    enabled: bool,
    icon: u8,
) -> egui::Response {
    toolbar_action_sized(ui, label, Vec2::new(width, 32.), selected, enabled, icon)
}
/// A toolbar button of `size`: Develop's are 32 points high, the Library's bars'
/// 22.
pub(in crate::app) fn toolbar_action_sized(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    selected: bool,
    enabled: bool,
    icon: u8,
) -> egui::Response {
    toolbar_segment(ui, label, size, selected, enabled, icon, Joined::Alone)
}
/// Which of a toolbar button's sides joins another button, as one control's
/// segments: square there, rounded on its outer side.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Joined {
    Alone,
    /// Its right side joins the next segment.
    Left,
    /// Its left side joins the segment before it.
    Right,
}
/// As [`toolbar_action_sized`], as a segment of one control `joined` to
/// its neighbour.
pub(in crate::app) fn toolbar_segment(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    selected: bool,
    enabled: bool,
    icon: u8,
    joined: Joined,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = enabled && response.hovered();
    let fill = palette.tone(if selected {
        Tone::HOVER
    } else if hover {
        Tone::OUTLINE
    } else {
        Tone::CARD
    });
    let r = radius::CONTROL as u8;
    let corners = match joined {
        Joined::Alone => egui::CornerRadius::same(r),
        Joined::Left => egui::CornerRadius {
            nw: r,
            sw: r,
            ne: 0,
            se: 0,
        },
        Joined::Right => egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: r,
            se: r,
        },
    };
    ui.painter().rect_filled(rect, corners, fill);
    let color = palette.tone(if !enabled {
        Tone::OUTLINE_STRONG
    } else if selected || hover {
        Tone::STRONG
    } else {
        Tone::LABEL
    });
    if !label.is_empty() {
        ui.painter().text(
            rect.center() + Vec2::new(if icon > 0 { 8. } else { 0. }, 0.),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(text::LABEL),
            color,
        );
    }
    let c = if label.is_empty() {
        rect.center()
    } else {
        Pos2::new(rect.left() + 13., rect.center().y)
    };
    let glyph = match icon {
        1 => Some(Icon::Undo),
        2 => Some(Icon::Redo),
        3 => Some(Icon::BeforeAfter),
        4 => Some(Icon::Search),
        5 => Some(Icon::Copy),
        6 => Some(Icon::Paste),
        7 => Some(Icon::Sync),
        8 => Some(Icon::Before),
        _ => None,
    };
    if let Some(glyph) = glyph {
        icons::paint_at(ui.painter(), glyph, c, 15., color);
    }
    // A button with text is a button to screen readers, called by its text unless its
    // caller names it ([`named`]), and enabled or not as it is drawn. An icon-only
    // button is left to its caller, which alone knows what to call it.
    if !label.is_empty() {
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
/// A resettable Develop panel; returns whether reset was clicked. A click names
/// its History step in `step`, before the contents are drawn with it.
pub(in crate::app) fn adjustment_section(
    ui: &mut egui::Ui,
    step: &mut StepName,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui, &mut StepName),
) -> bool {
    section_header(ui, title, HeaderButton::Reset, None, true, step, contents).clicked()
}
/// As [`adjustment_section`], starting collapsed until the user expands it (stored in
/// [`expanded_sections_id`]).
pub(in crate::app) fn collapsed_adjustment_section(
    ui: &mut egui::Ui,
    step: &mut StepName,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui, &mut StepName),
) -> bool {
    section_header(ui, title, HeaderButton::Reset, None, false, step, contents).clicked()
}
/// Seeds egui's section open/collapsed/solo widget cache from session state.
pub(in crate::app) fn seed_sections(
    ctx: &egui::Context,
    collapsed: &std::collections::BTreeSet<String>,
    expanded: &std::collections::BTreeSet<String>,
    solo: &std::collections::BTreeSet<String>,
) {
    ctx.data_mut(|d| {
        d.insert_temp(collapsed_sections_id(), collapsed.clone());
        d.insert_temp(expanded_sections_id(), expanded.clone());
        d.insert_temp(solo_sections_id(), solo.clone());
    });
}

/// Copies any section open/collapsed/solo changes back from egui's widget cache
/// into the editor's session state, returning `true` if anything changed.
pub(in crate::app) fn collect_sections(
    ctx: &egui::Context,
    collapsed: &mut std::collections::BTreeSet<String>,
    expanded: &mut std::collections::BTreeSet<String>,
    solo: &mut std::collections::BTreeSet<String>,
) -> bool {
    let mut changed = false;
    if let Some(next) =
        ctx.data(|d| d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id()))
        && next != *collapsed
    {
        *collapsed = next;
        changed = true;
    }
    if let Some(next) =
        ctx.data(|d| d.get_temp::<std::collections::BTreeSet<String>>(expanded_sections_id()))
        && next != *expanded
    {
        *expanded = next;
        changed = true;
    }
    if let Some(next) =
        ctx.data(|d| d.get_temp::<std::collections::BTreeSet<String>>(solo_sections_id()))
        && next != *solo
    {
        *solo = next;
        changed = true;
    }
    changed
}

/// Where the set of collapsed section titles lives in egui memory; the editor
/// seeds it from the session and saves it back when it changes.
pub(in crate::app) fn collapsed_sections_id() -> egui::Id {
    egui::Id::new("rawmakase-collapsed-sections")
}
/// Where the set of expanded titles for default-collapsed sections lives in egui
/// memory; the editor seeds it from the session and saves it back when it changes.
pub(in crate::app) fn expanded_sections_id() -> egui::Id {
    egui::Id::new("rawmakase-expanded-sections")
}
/// Section keys that start collapsed by default, so Solo Mode closes them by clearing
/// [`expanded_sections_id`] rather than writing them to [`collapsed_sections_id`].
fn default_collapsed_sections_id() -> egui::Id {
    egui::Id::new("rawmakase-default-collapsed-sections")
}
/// Section keys in [`SectionGroup::DevelopRight`] whose current recipe values
/// differ from the open photo's defaults, used to paint an edited dot and tune
/// the Reset icon's resting contrast.
pub(in crate::app) fn edited_sections_id() -> egui::Id {
    egui::Id::new("rawmakase-edited-sections")
}
/// The panel or sub-panel being drawn ("Detail", then "Sharpening"), so a
/// slider's step reads "Sharpening Amount" rather than "Amount".
pub(in crate::app) fn set_edit_context(ui: &egui::Ui, title: &str) {
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new("rawmakase-edit-context"), title.to_string()));
}
pub(in crate::app) fn edit_context(ui: &egui::Ui) -> String {
    ui.ctx()
        .data(|d| d.get_temp(egui::Id::new("rawmakase-edit-context")))
        .unwrap_or_default()
}
/// Collapsible Lightroom-style panel with no header button.
pub(in crate::app) fn section(
    ui: &mut egui::Ui,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui),
) {
    section_with(ui, title, HeaderButton::None, contents);
}
/// The button at the right of a panel header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum HeaderButton {
    None,
    /// Resets the panel (and names the History step).
    Reset,
    /// Adds an item, as the Snapshots panel's +; says what it adds.
    Add(&'static str),
}
/// [`section`] with a header button other than Reset, which names a History
/// step ([`adjustment_section`]); returns whether it was clicked.
pub(in crate::app) fn section_with(
    ui: &mut egui::Ui,
    title: &str,
    button: HeaderButton,
    contents: impl FnOnce(&mut egui::Ui),
) -> bool {
    let response = section_with_button(ui, title, button, contents);
    button != HeaderButton::None && response.clicked()
}
/// As [`section_with`], returning the header button's response so callers can
/// attach a popup menu or a custom tooltip to it.
pub(in crate::app) fn section_with_button(
    ui: &mut egui::Ui,
    title: &str,
    button: HeaderButton,
    contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    debug_assert!(button != HeaderButton::Reset, "Reset names a step");
    // Without Reset the header names no step.
    let mut unnamed = StepName::default();
    section_header(ui, title, button, None, true, &mut unnamed, |ui, _| {
        contents(ui)
    })
}
/// A resettable Develop panel with Lightroom's on/off switch in its header, over
/// the photo's `Enable*` setting; returns whether reset was clicked.
pub(in crate::app) fn switched_section(
    ui: &mut egui::Ui,
    step: &mut StepName,
    title: &str,
    switch: &mut PanelState,
    contents: impl FnOnce(&mut egui::Ui, &mut StepName),
) -> bool {
    section_header(
        ui,
        title,
        HeaderButton::Reset,
        Some(switch),
        true,
        step,
        contents,
    )
    .clicked()
}
/// The side of the window a panel is in. Solo Mode is per side, as in Lightroom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SectionGroup {
    DevelopLeft,
    DevelopRight,
    LibraryLeft,
    LibraryRight,
}
impl SectionGroup {
    /// A stable name, as saved in the session.
    pub(in crate::app) fn key(self) -> &'static str {
        match self {
            SectionGroup::DevelopLeft => "develop-left",
            SectionGroup::DevelopRight => "develop-right",
            SectionGroup::LibraryLeft => "library-left",
            SectionGroup::LibraryRight => "library-right",
        }
    }
}
/// Where the sides in Solo Mode live in egui memory, by [`SectionGroup::key`]; the
/// editor seeds it from the session and saves it back when it changes.
pub(in crate::app) fn solo_sections_id() -> egui::Id {
    egui::Id::new("rawmakase-solo-sections")
}
fn section_group_id() -> egui::Id {
    egui::Id::new("rawmakase-section-group")
}
/// Optional sub-scope (such as Develop's active Edit category) so Solo Mode's
/// `close_others` only collapses siblings within the active category while
/// keeping Solo Mode's on/off toggle shared on [`SectionGroup::key`].
fn section_scope_id() -> egui::Id {
    egui::Id::new("rawmakase-section-scope")
}
/// Every section title drawn so far in each scope, so Solo Mode can close the others.
fn section_titles_id() -> egui::Id {
    egui::Id::new("rawmakase-section-titles")
}
type SectionTitles = std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;
/// While alive, the sections drawn belong to one side of the window.
pub(in crate::app) struct SectionSide {
    ctx: egui::Context,
}
impl SectionSide {
    pub(in crate::app) fn enter(ui: &egui::Ui, group: SectionGroup) -> Self {
        ui.ctx().data_mut(|d| {
            d.insert_temp(section_group_id(), Some(group.key()));
            d.insert_temp::<Option<String>>(section_scope_id(), None);
        });
        Self {
            ctx: ui.ctx().clone(),
        }
    }
    /// Enters `group` with a narrower sibling `scope` (e.g. an Edit category)
    /// pre-populated with `siblings`, so Solo Mode toggles on `group` while
    /// closing only the siblings inside `scope`.
    pub(in crate::app) fn enter_scoped(
        ui: &egui::Ui,
        group: SectionGroup,
        scope: &str,
        siblings: &[&str],
    ) -> Self {
        let bucket = format!("{}:{scope}", group.key());
        ui.ctx().data_mut(|d| {
            d.insert_temp(section_group_id(), Some(group.key()));
            d.insert_temp(section_scope_id(), Some(bucket.clone()));
            let entry = d
                .get_temp_mut_or_default::<SectionTitles>(section_titles_id())
                .entry(bucket)
                .or_default();
            for s in siblings {
                entry.insert((*s).to_string());
            }
        });
        Self {
            ctx: ui.ctx().clone(),
        }
    }
}
impl Drop for SectionSide {
    fn drop(&mut self) {
        self.ctx.data_mut(|d| {
            d.insert_temp::<Option<&'static str>>(section_group_id(), None);
            d.insert_temp::<Option<String>>(section_scope_id(), None);
        });
    }
}
fn current_group(ui: &egui::Ui) -> Option<&'static str> {
    ui.ctx()
        .data(|d| d.get_temp::<Option<&'static str>>(section_group_id()))
        .flatten()
}
fn current_scope(ui: &egui::Ui) -> Option<String> {
    ui.ctx()
        .data(|d| d.get_temp::<Option<String>>(section_scope_id()))
        .flatten()
}
fn solo(ui: &egui::Ui, group: &str) -> bool {
    ui.ctx().data(|d| {
        d.get_temp::<std::collections::BTreeSet<String>>(solo_sections_id())
            .is_some_and(|set| set.contains(group))
    })
}
fn is_default_collapsed(ui: &egui::Ui, title: &str) -> bool {
    ui.ctx().data(|d| {
        d.get_temp::<std::collections::BTreeSet<String>>(default_collapsed_sections_id())
            .is_some_and(|set| set.contains(title))
    })
}
fn set_open(ui: &egui::Ui, title: &str, open: bool) {
    let default_collapsed = is_default_collapsed(ui, title);
    ui.ctx().data_mut(|d| {
        if default_collapsed {
            let expanded = d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                expanded_sections_id(),
            );
            if open {
                expanded.insert(title.to_string());
            } else {
                expanded.remove(title);
            }
            if d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
                .is_some_and(|set| set.contains(title))
            {
                d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                    collapsed_sections_id(),
                )
                .remove(title);
            }
        } else {
            let set = d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                collapsed_sections_id(),
            );
            if open {
                set.remove(title);
            } else {
                set.insert(title.to_string());
            }
        }
    });
}
/// Whether the default-open section `key` is currently expanded in egui's
/// session-backed section cache.
pub(in crate::app) fn section_is_open(ui: &egui::Ui, key: &str) -> bool {
    !ui.ctx().data(|d| {
        d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
            .is_some_and(|set| set.contains(key))
    })
}
/// Sets whether the default-open section `key` is expanded in egui's
/// session-backed section cache.
pub(in crate::app) fn set_section_open(ui: &egui::Ui, key: &str, open: bool) {
    set_open(ui, key, open);
}
/// Whether a section whose default depends on content (`default_open`) is
/// currently expanded. Explicit user toggles win over `default_open`.
pub(in crate::app) fn section_is_open_or(ui: &egui::Ui, key: &str, default_open: bool) -> bool {
    ui.ctx().data(|d| {
        if d.get_temp::<std::collections::BTreeSet<String>>(expanded_sections_id())
            .is_some_and(|set| set.contains(key))
        {
            return true;
        }
        if d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
            .is_some_and(|set| set.contains(key))
        {
            return false;
        }
        default_open
    })
}
/// Explicitly opens or closes a dynamic-default section (paired with
/// [`section_is_open_or`]), updating the corresponding set and clearing the
/// opposite one without creating empty sets.
pub(in crate::app) fn set_section_open_explicit(ui: &egui::Ui, key: &str, open: bool) {
    ui.ctx().data_mut(|d| {
        if open {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(expanded_sections_id())
                .insert(key.to_string());
            if d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
                .is_some_and(|set| set.contains(key))
            {
                d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                    collapsed_sections_id(),
                )
                .remove(key);
            }
        } else {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(collapsed_sections_id())
                .insert(key.to_string());
            if d.get_temp::<std::collections::BTreeSet<String>>(expanded_sections_id())
                .is_some_and(|set| set.contains(key))
            {
                d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                    expanded_sections_id(),
                )
                .remove(key);
            }
        }
    });
}
/// Removes `key` from [`collapsed_sections_id`] without inserting it into
/// [`expanded_sections_id`], letting a dynamic-default section fall back to
/// its content-driven default.
pub(in crate::app) fn clear_section_collapsed(ui: &egui::Ui, key: &str) {
    ui.ctx().data_mut(|d| {
        if d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
            .is_some_and(|set| set.contains(key))
        {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(collapsed_sections_id())
                .remove(key);
        }
    });
}
/// Removes `key` from [`expanded_sections_id`] without inserting it into
/// [`collapsed_sections_id`], letting a dynamic-default section fall back to
/// its content-driven default.
pub(in crate::app) fn clear_section_expanded(ui: &egui::Ui, key: &str) {
    ui.ctx().data_mut(|d| {
        if d.get_temp::<std::collections::BTreeSet<String>>(expanded_sections_id())
            .is_some_and(|set| set.contains(key))
        {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(expanded_sections_id())
                .remove(key);
        }
    });
}
/// Whether the UI is currently inside a [`SectionSide`].
pub(in crate::app) fn in_section_side(ui: &egui::Ui) -> bool {
    current_group(ui).is_some()
}
/// Whether the enclosing [`SectionSide`] is in Solo Mode.
pub(in crate::app) fn solo_mode_active(ui: &egui::Ui) -> bool {
    current_group(ui).is_some_and(|g| solo(ui, g))
}
/// Turns Solo Mode on or off for the enclosing [`SectionSide`]. Does not close
/// other panels on that side; callers managing their own subsection group close
/// their siblings.
pub(in crate::app) fn set_solo_mode(ui: &egui::Ui, on: bool) {
    let Some(group) = current_group(ui) else {
        return;
    };
    ui.ctx().data_mut(|d| {
        let set =
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(solo_sections_id());
        if on {
            set.insert(group.to_string());
        } else {
            set.remove(group);
        }
    });
}
/// Opens the section `title`, as a click on its header does: in Solo Mode the
/// others in its scope close.
pub(in crate::app) fn open_section(ui: &egui::Ui, title: &str) {
    let key = section_key(title);
    set_open(ui, key, true);
    if let Some(group) = current_group(ui).filter(|g| solo(ui, g)) {
        let scope = current_scope(ui);
        close_others(ui, scope.as_deref().unwrap_or(group), key);
    }
}
/// Closes every other section in `scope`, as opening one in Solo Mode does.
fn close_others(ui: &egui::Ui, scope: &str, title: &str) {
    let others: Vec<String> = ui.ctx().data(|d| {
        d.get_temp::<SectionTitles>(section_titles_id())
            .and_then(|titles| titles.get(scope).cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|other| other != title)
            .collect()
    });
    for other in others {
        set_open(ui, &other, false);
    }
}
/// Turns Solo Mode on or off for `group`; turning it on leaves only `title`
/// open inside `scope`.
fn toggle_solo(ui: &egui::Ui, group: &str, scope: &str, title: &str) {
    let on = !solo(ui, group);
    ui.ctx().data_mut(|d| {
        let set =
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(solo_sections_id());
        if on {
            set.insert(group.to_string());
        } else {
            set.remove(group);
        }
    });
    if on {
        close_others(ui, scope, title);
    }
}
/// The name a section's open state and Solo Mode go by. B&W replaces the Color
/// Mixer in the same place when a photo is black and white, as in Lightroom, so
/// they open and close as one panel.
fn section_key(title: &str) -> &str {
    match title {
        "B&W" => "Color Mixer",
        title => title,
    }
}
fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    button: HeaderButton,
    switch: Option<&mut PanelState>,
    default_open: bool,
    step: &mut StepName,
    contents: impl FnOnce(&mut egui::Ui, &mut StepName),
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let resettable = button != HeaderButton::None;
    let id = ui.make_persistent_id(("adjustment-section-v3", title));
    let key = section_key(title);
    let group = current_group(ui);
    let scope = current_scope(ui);
    if !default_open {
        ui.ctx().data_mut(|d| {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                default_collapsed_sections_id(),
            )
            .insert(key.to_string());
        });
    }
    if let Some(group) = group {
        let bucket = scope.as_deref().unwrap_or(group);
        ui.ctx().data_mut(|d| {
            d.get_temp_mut_or_default::<SectionTitles>(section_titles_id())
                .entry(bucket.to_string())
                .or_default()
                .insert(key.to_string());
        });
    }
    let mut open = if default_open {
        !ui.ctx().data(|d| {
            d.get_temp::<std::collections::BTreeSet<String>>(collapsed_sections_id())
                .is_some_and(|set| set.contains(key))
        })
    } else {
        ui.ctx().data(|d| {
            d.get_temp::<std::collections::BTreeSet<String>>(expanded_sections_id())
                .is_some_and(|set| set.contains(key))
        })
    };
    let sidebar = group == Some(SectionGroup::LibraryLeft.key());
    // Contents, and the header's title and chevron over them, from the panel's
    // edges.
    let content_inset = if group == Some(SectionGroup::DevelopRight.key())
        || group == Some(SectionGroup::DevelopLeft.key())
        || group == Some(SectionGroup::LibraryRight.key())
    {
        inset::ADJUSTMENT_CONTENT
    } else {
        inset::SECTION_CONTENT
    };
    // Space parts the panels; the catalog's sidebar lists sources closer.
    ui.add_space(if sidebar { space::M } else { inset::SECTION });
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), size::HEADER),
        Sense::hover(),
    );
    // Outside the catalog's sidebar the chevron keeps the header's right end,
    // its buttons before it.
    let chevron_rect = (!sidebar).then(|| {
        Rect::from_center_size(
            // The 12 pt chevron ends where the contents do.
            Pos2::new(rect.right() - content_inset - 6., rect.center().y),
            Vec2::splat(24.),
        )
    });
    let end = chevron_rect.map_or(rect.right(), |c| c.left());
    let reset_rect = if sidebar {
        // Centred on the sidebar's right column of chevrons and counts.
        Rect::from_center_size(Pos2::new(end - 15.5, rect.center().y), Vec2::splat(22.))
    } else {
        Rect::from_center_size(Pos2::new(end - 14., rect.center().y), Vec2::splat(24.))
    };
    let right = if resettable { reset_rect.left() } else { end };
    let switch_rect =
        Rect::from_center_size(Pos2::new(right - 18., rect.center().y), Vec2::new(26., 20.));
    let toggle_right = if switch.is_some() {
        switch_rect.left()
    } else {
        right
    };
    let toggle_rect = Rect::from_min_max(rect.min, Pos2::new(toggle_right, rect.bottom()));
    let toggle = ui
        .interact(toggle_rect, id.with("toggle"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let chevron = chevron_rect.map(|c| {
        ui.interact(c, id.with("chevron"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    });
    let reset = ui.interact(
        reset_rect,
        id.with("reset"),
        if resettable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let reset = match button {
        HeaderButton::Reset => named(reset, &format!("Reset {title}"))
            .on_hover_text(format!("Reset {title}"))
            .on_hover_cursor(egui::CursorIcon::PointingHand),
        HeaderButton::Add(what) => named(reset, what)
            .on_hover_text(what)
            .on_hover_cursor(egui::CursorIcon::PointingHand),
        HeaderButton::None => reset,
    };
    let enabled = switch.as_deref().is_none_or(|s| *s == PanelState::On);
    let hovered = toggle.hovered() || chevron.as_ref().is_some_and(|c| c.hovered());
    // Every panel's header is a quiet caption with its chevron on the right.
    // In the catalog's sidebar both show only while hovered (the chevron also
    // while folded); elsewhere the header is a band with its chevron always.
    if !sidebar || hovered {
        let fill = match (sidebar, hovered) {
            (true, _) => Tone::CARD,
            (false, true) => Tone::RAISED,
            (false, false) => Tone::FIELD,
        };
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(fill));
    }
    let develop_right = group == Some(SectionGroup::DevelopRight.key());
    let edited = develop_right
        && ui.ctx().data(|d| {
            d.get_temp::<std::collections::BTreeSet<String>>(edited_sections_id())
                .is_some_and(|set| set.contains(key))
        });
    // Over the sidebar rows' text at their 10 px inset; elsewhere over the
    // contents' labels. In a narrow panel a long title ends in an ellipsis
    // short of the header's buttons rather than running under them.
    let title_left = rect.left() + if sidebar { 10. } else { content_inset };
    let title_color = palette.tone(if enabled { Tone::TEXT } else { Tone::DISABLED });
    const EDITED_DOT_RADIUS: f32 = 2.25;
    let dot_reserve = if edited {
        space::XS + EDITED_DOT_RADIUS * 2.
    } else {
        0.
    };
    let mut job = egui::text::LayoutJob::single_section(
        title.to_uppercase(),
        egui::TextFormat::simple(egui::FontId::proportional(text::SMALL), title_color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (toggle_right - space::S - dot_reserve - title_left).max(0.),
    );
    let galley = ui.painter().layout_job(job);
    let title_width = galley.size().x;
    ui.painter().galley(
        Pos2::new(title_left, rect.center().y - galley.size().y / 2.),
        galley,
        title_color,
    );
    if edited {
        let dot_x = title_left + title_width + space::XS + EDITED_DOT_RADIUS;
        if dot_x + EDITED_DOT_RADIUS <= toggle_right - space::XS {
            ui.painter().circle_filled(
                Pos2::new(dot_x, rect.center().y),
                EDITED_DOT_RADIUS,
                palette.edited_dot(),
            );
        }
    }
    if !sidebar || hovered || !open {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        // Ending where the sidebar's counts do, or just left of its header button.
        let x = chevron_rect.map_or(
            if resettable {
                right - 10.
            } else {
                right - 15.5
            },
            |c| c.center().x,
        );
        let tint = palette.tone(if hovered { Tone::SOFT } else { Tone::DISABLED });
        icons::paint_at(
            ui.painter(),
            chevron,
            Pos2::new(x, rect.center().y),
            12.,
            tint,
        );
    }
    if resettable {
        let popup_open =
            egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&reset));
        let lit = reset.hovered() || popup_open;
        if lit && matches!(button, HeaderButton::Add(_)) {
            ui.painter()
                .rect_filled(reset_rect, radius::CONTROL, palette.tone(Tone::RAISED));
        }
        let color = palette.tone(if lit {
            Tone::STRONG
        } else if develop_right && matches!(button, HeaderButton::Reset) && !edited {
            Tone::DISABLED
        } else {
            Tone::SECONDARY
        });
        let icon = if matches!(button, HeaderButton::Add(_)) {
            Icon::Add
        } else {
            Icon::Reset
        };
        icons::paint_at(ui.painter(), icon, reset_rect.center(), 12., color);
    }
    if let Some(state) = switch {
        let response = ui
            .interact(switch_rect, id.with("switch"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(match state {
                PanelState::On => format!("Turn {title} off"),
                PanelState::Off => format!("Turn {title} on"),
            });
        paint_switch(
            ui.painter(),
            switch_rect.center(),
            *state,
            response.hovered(),
        );
        if response.clicked() {
            *state = match state {
                PanelState::On => PanelState::Off,
                PanelState::Off => PanelState::On,
            };
        }
    }
    if let Some(group) = group {
        let scope_bucket = scope.clone().unwrap_or_else(|| group.to_string());
        context_menu(&toggle, |ui| {
            // Menu rows fill the width they are given, and an unsized popup gives
            // them all it can.
            menu_width(ui, 160.);
            if menu_item(ui, "Solo Mode", "", true, solo(ui, group)) {
                toggle_solo(ui, group, &scope_bucket, key);
                ui.close();
            }
        });
    }
    if (toggle.clicked() && !context_clicked(&toggle))
        || chevron.as_ref().is_some_and(|c| c.clicked())
    {
        open = !open;
        set_open(ui, key, open);
        if open && let Some(group) = group.filter(|g| solo(ui, g)) {
            close_others(ui, scope.as_deref().unwrap_or(group), key);
        }
    }
    if button == HeaderButton::Reset && reset.clicked() {
        step.name(format!("Reset {title}"), String::new());
    }
    if open {
        set_edit_context(ui, title);
        // The catalog's rows span its sidebar, their own inset making the margin.
        let side = if group == Some(SectionGroup::LibraryLeft.key()) {
            0
        } else {
            content_inset as i8
        };
        // Scope ids per section so equal slider labels (e.g. two "Amount"s) never clash.
        ui.push_id(title, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: side,
                    right: side,
                    top: space::M as i8,
                    bottom: space::L as i8,
                })
                .show(ui, |ui| {
                    let prev_top = ui.ctx().data(|d| d.get_temp::<f32>(section_top_id()));
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(section_top_id(), ui.cursor().top()));
                    contents(ui, step);
                    ui.ctx().data_mut(|d| match prev_top {
                        Some(top) => {
                            d.insert_temp(section_top_id(), top);
                        }
                        None => {
                            d.remove::<f32>(section_top_id());
                        }
                    });
                });
        });
    }
    reset
}
fn section_top_id() -> egui::Id {
    egui::Id::new("rawmakase-section-content-top")
}
/// Whether `ui`'s cursor is at the top of the enclosing collapsible section's
/// body (or, outside a section, at the top of `ui` itself). Used by inspector
/// subheadings to omit their top hairline when they immediately follow a
/// section header.
pub(in crate::app) fn at_section_top(ui: &egui::Ui) -> bool {
    let top = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(section_top_id()))
        .unwrap_or_else(|| ui.min_rect().top());
    (ui.cursor().top() - top).abs() < 1.
}
/// An on/off switch drawn as the panels' is, in a 26 × 20 px slot: what
/// [`paint_switch`] draws, clickable on its own. Named `label` for screen
/// readers. Returns whether it was clicked; the caller turns it.
pub(in crate::app) fn switch(ui: &mut egui::Ui, on: bool, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(26., 20.), Sense::click());
    switch_at(ui, rect, on, label, response)
}
/// [`switch`] at `rect`, over what was laid out there: a row it sits on
/// takes no click on it.
pub(in crate::app) fn switch_in(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    on: bool,
    label: &str,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    switch_at(ui, rect, on, label, response)
}
fn switch_at(
    ui: &mut egui::Ui,
    rect: Rect,
    on: bool,
    label: &str,
    response: egui::Response,
) -> egui::Response {
    let enabled = ui.is_enabled();
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, label));
    paint_switch(
        ui.painter(),
        rect.center(),
        if on { PanelState::On } else { PanelState::Off },
        response.hovered() && enabled,
    );
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
/// Lightroom's panel switch: a small track with its knob to the right when on.
fn paint_switch(painter: &egui::Painter, c: Pos2, state: PanelState, hovered: bool) {
    let palette = theme::palette(painter.ctx());
    let track = Rect::from_center_size(c, Vec2::new(20., 10.));
    let on = state == PanelState::On;
    painter.rect_filled(
        track,
        5.,
        palette.tone(match (on, hovered) {
            (true, true) => Tone::LABEL,
            (true, false) => Tone::SECONDARY,
            (false, true) => Tone::OUTLINE_STRONG,
            (false, false) => Tone::CARD,
        }),
    );
    painter.rect_stroke(
        track,
        5.,
        Stroke::new(
            1.,
            palette.tone(if on { Tone::FAINT } else { Tone::DISABLED }),
        ),
        egui::StrokeKind::Inside,
    );
    let knob = if on {
        track.right_center() - Vec2::new(5., 0.)
    } else {
        track.left_center() + Vec2::new(5., 0.)
    };
    painter.circle_filled(
        knob,
        3.5,
        palette.tone(if on { Tone::STRONG } else { Tone::MUTED }),
    );
}
#[derive(Clone, Default)]
struct CurveInteraction {
    selected: Option<usize>,
    dragging: Option<CurveDrag>,
}
/// A point being dragged. The point follows the pointer's movement rather than
/// its position, so Shift and Alt can change how it follows mid-drag without a
/// jump, and grabbing a point off its centre doesn't snap it to the pointer.
#[derive(Clone, Copy)]
struct CurveDrag {
    point: usize,
    /// Where the point would be on screen without its neighbours and the well
    /// holding it back. Kept unclamped during normal drags so dragging past a
    /// limit and back returns the point to the pointer's offset; re-anchored
    /// when entering fine mode so pulling back doesn't cross 10× the overshoot.
    at: Pos2,
    /// The pointer's position in the frame before.
    pointer: Pos2,
    /// Whether Alt/Option fine mode was held in the frame before.
    fine: bool,
    /// How far the axes went when it was grabbed, which `at` is a place on.
    top: f32,
}
/// How near a point, in points, a press grabs it.
const CURVE_POINT_REACH: f32 = 9.;
/// How much of the pointer's movement an Alt-dragged point follows, as in
/// Lightroom.
const CURVE_FINE_DRAG: f32 = 0.1;
/// What the point curve's right-click menu asked for. The Tone Curve panel
/// carries it out, since it reaches every channel and the copied curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CurveMenuChoice {
    ResetChannel,
    ResetAll,
    Copy,
    Paste,
}
/// What the point curve's right-click menu offers.
#[derive(Clone, Copy, Default)]
pub(in crate::app) struct CurveMenu {
    /// Whether any channel differs from linear, for Reset All Channels.
    pub(in crate::app) any_changed: bool,
    /// The channel of the copied curve, for Paste; none before a copy.
    pub(in crate::app) copied: Option<usize>,
}
/// The point curve's channels as its menu and History name them; 0 is RGB.
pub(in crate::app) const CURVE_CHANNEL_NAMES: [&str; 4] = ["RGB", "Red", "Green", "Blue"];
/// Corner radius of a curve's well.
const CURVE_RADIUS: f32 = radius::CONTROL;
/// A curve's well: a dark field with the photo's `histogram` behind the curve, grey for
/// RGB (`channel` 0) and in the channel's color for R, G and B (1–3), over its axis, black
/// to `top` (above 1 in HDR); a grid of quarters up to white, brighter there, and of stops
/// above it; and the identity diagonal.
fn curve_backdrop(
    ui: &egui::Ui,
    rect: Rect,
    histogram: &[[u32; 256]; 3],
    channel: usize,
    top: f32,
) {
    let palette = theme::palette(ui.ctx());
    let painter = ui.painter();
    painter.rect_filled(rect, CURVE_RADIUS, palette.tone(Tone::DEEP));
    let bins: Vec<f32> = (0..256)
        .map(|i| match channel {
            1..=3 => histogram[channel - 1][i] as f32,
            _ => histogram.iter().map(|h| h[i] as f32).sum::<f32>(),
        })
        .collect();
    // Ignore the extreme bins when scaling so clipped pixels don't flatten the rest.
    let max = bins[1..255].iter().copied().fold(1., f32::max);
    let fill = match channel {
        1..=3 => curve_color(&palette, channel).gamma_multiply(0.22),
        _ => palette.tone(Tone::RAISED),
    };
    if bins.iter().any(|v| *v > 0.) {
        // Inside the rounded corners, so the fill never pokes past them.
        let area = rect.shrink2(Vec2::new(CURVE_RADIUS / 2., 1.));
        let mut mesh = egui::Mesh::default();
        for (i, v) in bins.iter().enumerate() {
            let x = area.left() + i as f32 / 255. * area.width();
            let h = ((v / max).sqrt()).min(1.) * area.height() * 0.85;
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(Pos2::new(x, area.bottom()), fill);
            mesh.colored_vertex(Pos2::new(x, area.bottom() - h), fill);
            if i > 0 {
                mesh.add_triangle(base - 2, base - 1, base);
                mesh.add_triangle(base - 1, base, base + 1);
            }
        }
        painter.add(mesh);
    }
    let quarters = (1..4).map(|i| (i as f32 / 4., 14));
    let stops = (0..4).map(|i| crate::color::hdr_curve::encode((i as f32).exp2()));
    let stops = stops.map(|e| (e, if e > 1. { 14 } else { 44 }));
    for (e, alpha) in quarters.chain(stops.filter(|_| top > 1.)) {
        let grid = Stroke::new(1., Color32::from_white_alpha(alpha));
        let t = e / top;
        let x = rect.left() + t * rect.width();
        let y = rect.bottom() - t * rect.height();
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid,
        );
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid,
        );
    }
    painter.line_segment(
        [rect.left_bottom(), rect.right_top()],
        Stroke::new(1., Color32::from_white_alpha(28)),
    );
    painter.rect_stroke(
        rect,
        CURVE_RADIUS,
        Stroke::new(1., palette.tone(Tone::CARD)),
        egui::StrokeKind::Outside,
    );
}
fn curve_color(palette: &theme::Palette, channel: usize) -> Color32 {
    match channel {
        1 => Color32::from_rgb(240, 110, 100),
        2 => Color32::from_rgb(120, 215, 125),
        3 => Color32::from_rgb(120, 160, 245),
        _ => palette.tone(Tone::BRIGHT),
    }
}
/// The width of [`curve_channels`]: four 22 pt dots.
pub(in crate::app) const CURVE_CHANNELS_WIDTH: f32 = 4. * 22.;
/// The point curve's channel picker: a dot in each channel's color, RGB's
/// white, the selected one ringed. Returns whether the channel changed.
pub(in crate::app) fn curve_channels(ui: &mut egui::Ui, channel: &mut usize) -> bool {
    let palette = theme::palette(ui.ctx());
    let mut changed = false;
    for (index, name) in CURVE_CHANNEL_NAMES.into_iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.), Sense::click());
        let selected = *channel == index;
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, selected, name)
        });
        let response = response
            .on_hover_text(format!("{name} curve"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let color = curve_color(&palette, index);
        let center = rect.center();
        if selected {
            ui.painter().circle_filled(center, 5., color);
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.5, color.gamma_multiply(0.7)));
        } else {
            let strength = if response.hovered() { 0.85 } else { 0.45 };
            ui.painter()
                .circle_filled(center, 5., color.gamma_multiply(strength));
        }
        if response.clicked() && !selected {
            *channel = index;
            changed = true;
        }
    }
    changed
}
/// A small read-out in a curve's top-left corner: what is under the pointer.
fn curve_overlay(ui: &egui::Ui, rect: Rect, text: &str) {
    let palette = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::monospace(text::MICRO),
        palette.tone(Tone::SOFT),
    );
    let pos = rect.left_top() + Vec2::new(space::S, space::S);
    let back = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(space::XS, space::XXS));
    ui.painter().rect_filled(
        back,
        radius::SMALL,
        palette.tone(Tone::DEEP).gamma_multiply(0.85),
    );
    ui.painter()
        .galley_with_override_text_color(pos, galley, palette.tone(Tone::SOFT));
}
/// The parametric curve: dragging up or down in the graph changes the region
/// under the pointer, and the three handles below move the region splits.
/// `targeted` is the region a Targeted Adjustment Tool drag is moving, which
/// shows as a hovered one does; `marks` are the photo's marks on the curve.
pub(in crate::app) fn parametric_curve_ui(
    ui: &mut egui::Ui,
    effects: &mut crate::model::effects::Effects,
    histogram: &[[u32; 256]; 3],
    targeted: Option<usize>,
    marks: PhotoMarks,
    top: f32,
) {
    let palette = theme::palette(ui.ctx());
    let size = ui.available_width();
    let (outer, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let rect = outer.shrink(5.);
    curve_backdrop(ui, rect, histogram, 0, top);
    let hover = response.hover_pos().filter(|p| rect.contains(*p));
    let hovered_region =
        hover.map(|p| effects.parametric_region((p.x - rect.left()) / rect.width()));
    let photo_region = marks
        .dot
        .map(|x| effects.parametric_region(x.clamp(0., 1.)));
    let active_region = hovered_region.or(targeted).or(photo_region);
    if let Some(i) = active_region {
        let bounds = [
            0.,
            effects.splits[0],
            effects.splits[1],
            effects.splits[2],
            1.,
        ];
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(
                rect.left() + bounds[i] * rect.width()..=rect.left() + bounds[i + 1] * rect.width(),
                rect.y_range(),
            ),
            0.,
            Color32::from_white_alpha(14),
        );
    }
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
    {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
        let i = effects.parametric_region((origin.x - rect.left()) / rect.width());
        let delta = -response.drag_delta().y / rect.height() * 2.;
        effects.parametric[i] = (effects.parametric[i] + delta).clamp(-1., 1.);
    }
    if response.double_clicked()
        && let Some(i) = hovered_region
    {
        effects.parametric[i] = 0.;
    }
    let samples = crate::develop::parametric::samples(effects, 128);
    let pts: Vec<_> = samples
        .iter()
        .enumerate()
        .map(|(i, y)| {
            Pos2::new(
                rect.left() + i as f32 / 128. * rect.width(),
                rect.bottom() - y * rect.height(),
            )
        })
        .collect();
    let line_color = palette.tone(Tone::BRIGHT);
    ui.painter()
        .with_clip_rect(rect.expand(1.))
        .add(egui::Shape::line(pts, Stroke::new(1.75, line_color)));
    draw_photo_marks(ui.painter(), rect, marks, line_color, |x| {
        let f = x * 128.;
        let idx = (f as usize).min(127);
        let y = samples[idx] + (samples[idx + 1] - samples[idx]) * (f - idx as f32);
        Pos2::new(
            rect.left() + x * rect.width(),
            rect.bottom() - y * rect.height(),
        )
    });
    let name = hovered_region.map(|i| ["Shadows", "Darks", "Lights", "Highlights"][i]);
    if let Some(i) = active_region {
        let region = ["Shadows", "Darks", "Lights", "Highlights"][i];
        curve_overlay(
            ui,
            rect,
            &format!("{region} {:+.0}", effects.parametric[i] * 100.),
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::ResizeVertical)
        .on_hover_text(name.map_or(String::new(), |n| {
            format!("{n}: drag up or down · double-click to reset")
        }));
    // Split handles, as under Lightroom's parametric curve.
    let (strip, _) = ui.allocate_exact_size(Vec2::new(size, 14.), Sense::hover());
    let track = strip.shrink2(Vec2::new(4., 0.));
    ui.painter().rect_filled(
        Rect::from_x_y_ranges(track.x_range(), track.top() + 2.0..=track.top() + 4.),
        1.,
        palette.tone(Tone::HOVER),
    );
    for i in 0..3 {
        let x = track.left() + effects.splits[i] * track.width();
        let handle = Rect::from_center_size(Pos2::new(x, track.center().y), Vec2::new(12., 14.));
        let r = ui
            .interact(handle, ui.id().with(("split", i)), Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let lo = if i == 0 {
                0.05
            } else {
                effects.splits[i - 1] + 0.05
            };
            let hi = if i == 2 {
                0.95
            } else {
                effects.splits[i + 1] - 0.05
            };
            effects.splits[i] = ((p.x - track.left()) / track.width()).clamp(lo, hi);
        }
        if r.double_clicked() {
            effects.splits[i] = [0.25, 0.5, 0.75][i];
        }
        let color = palette.tone(if r.hovered() || r.dragged() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        let top = Pos2::new(x, track.top() + 3.);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![top, top + Vec2::new(5., 9.), top + Vec2::new(-5., 9.)],
            color,
            Stroke::NONE,
        ));
    }
}
/// The point curve of `channel` (0 is RGB, 1–3 are R, G, B) over `histogram`.
/// Click adds a point where clicked, or on the line with Alt, and drag shapes
/// it: with Shift it moves only up and down, with Alt at a tenth of the
/// pointer's pace, as in Lightroom. Right-click or double-click removes a
/// point; right-click elsewhere opens the menu `menu` describes, and its choice
/// is returned. `marks` are the photo's marks on the curve; `targeted_point` is
/// the index of a point the Targeted Adjustment Tool is dragging, lit as one
/// under the pointer is. Both axes go from black to `top`: white, or four stops above
/// it in HDR ([`crate::model::recipe::Recipe::curve_top`]). A point above it is shown at the
/// top edge.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn tone_curve_ui(
    ui: &mut egui::Ui,
    curve: &mut crate::color::curve::ToneCurve,
    histogram: &[[u32; 256]; 3],
    channel: usize,
    menu: CurveMenu,
    marks: PhotoMarks,
    targeted_point: Option<usize>,
    top: f32,
) -> Option<CurveMenuChoice> {
    let palette = theme::palette(ui.ctx());
    let id = ui.make_persistent_id("tone-curve-editor");
    let origin_id = id.with("escape-origin");
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<CurveInteraction>(id))
        .unwrap_or_default();
    let (just_cancelled, suppress) = check_escape_drag(ui.ctx(), id);
    if just_cancelled {
        if let Some(origin) = ui
            .ctx()
            .data_mut(|d| d.remove_temp::<crate::color::curve::ToneCurve>(origin_id))
        {
            *curve = origin;
        }
        state.dragging = None;
    }
    state.selected = state.selected.filter(|i| *i < curve.points.len());
    state.dragging = state.dragging.filter(|d| d.point < curve.points.len());
    // HDR switched meanwhile, by a dial say: the drag ends there, as its place on the
    // other axes means another tone.
    if state.dragging.is_some_and(|d| d.top != top) {
        state.dragging = None;
        clear_escape_drag(ui.ctx(), id);
        ui.ctx()
            .data_mut(|d| d.remove::<crate::color::curve::ToneCurve>(origin_id));
    }
    let (outer, response) =
        ui.allocate_exact_size(Vec2::splat(ui.available_width()), Sense::click_and_drag());
    {
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| {
            let entry = d.get_temp_mut_or_default::<(Vec<egui::Id>, u64)>(egui::Id::new(
                FOCUSED_CURVE_ID_KEY,
            ));
            if entry.1 != pass {
                entry.0.clear();
                entry.1 = pass;
            }
            entry.0.push(response.id);
        });
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), "Point curve")
    });
    let rect = outer.shrink(5.);
    let screen = |p: [f32; 2]| {
        Pos2::new(
            rect.left() + p[0] / top * rect.width(),
            rect.bottom() - p[1] / top * rect.height(),
        )
    };
    // With HDR off a point above white lies at the top edge, where the curve is cut, to be
    // moved or removed; one right of white is past the axis and isn't shown.
    let shown = |p: &[f32; 2]| p[0] <= top;
    let held = |p: [f32; 2]| [p[0], p[1].min(top)];
    let snap = curve.natural;
    let value = |p: Pos2| {
        let p = [
            (p.x - rect.left()) / rect.width() * top,
            (rect.bottom() - p.y) / rect.height() * top,
        ];
        if snap {
            p.map(|v| (v * 255.).round() / 255.)
        } else {
            p
        }
    };
    let pointer = response
        .interact_pointer_pos()
        .or_else(|| ui.input(|i| i.pointer.hover_pos()));
    let hit = pointer.and_then(|p| {
        curve
            .points
            .iter()
            .position(|q| shown(q) && screen(held(*q)).distance(p) < CURVE_POINT_REACH)
    });
    let (vertical, fine, ctrl_context) = ui.input(|i| {
        (
            i.modifiers.shift,
            i.modifiers.alt,
            cfg!(target_os = "macos") && i.modifiers.ctrl,
        )
    });
    let context = context_clicked(&response);
    let menu_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    let primary_drag_started =
        response.drag_started_by(egui::PointerButton::Primary) && !ctrl_context;
    // Discard any leftover canvas drag if the curve was hidden while the button
    // was held and released elsewhere (so `response.drag_stopped()` never fired).
    if !just_cancelled
        && !primary_drag_started
        && !response.dragged_by(egui::PointerButton::Primary)
        && !response.drag_stopped()
        && state.dragging.take().is_some()
    {
        clear_escape_drag(ui.ctx(), id);
        ui.ctx()
            .data_mut(|d| d.remove::<crate::color::curve::ToneCurve>(origin_id));
    }
    // A double-click on a point removes it, as a right-click does. Its first
    // click selected the point, or added one that the second removes again.
    // While the curve's menu is open, clicking the well only closes it.
    let removing = context || (response.double_clicked() && hit.is_some());
    if !menu_open && !suppress {
        if removing {
            if let Some(i) = hit
                && curve.remove(i)
            {
                state.selected = None;
                state.dragging = None;
                clear_escape_drag(ui.ctx(), id);
            }
        } else if primary_drag_started || response.clicked() {
            response.request_focus();
            let pre_drag_curve = primary_drag_started.then(|| curve.clone());
            // The press, not where the pointer is now, picks the point: a fast first
            // movement still drags the point that was pressed.
            let origin = if primary_drag_started {
                ui.input(|i| i.pointer.press_origin()).or(pointer)
            } else {
                pointer
            };
            if let Some(p) = origin {
                let hit = curve
                    .points
                    .iter()
                    .position(|q| shown(q) && screen(held(*q)).distance(p) < CURVE_POINT_REACH);
                let i = hit.or_else(|| {
                    // With Alt, as in Lightroom, the point goes on the line, so
                    // adding it doesn't bend the curve.
                    let [x, y] = value(p);
                    let y = if fine {
                        let line = curve.evaluate_to(x.clamp(0., top), top);
                        if snap {
                            (line * 255.).round() / 255.
                        } else {
                            line
                        }
                    } else {
                        y
                    };
                    let i = curve.insert_to([x, y], top).index();
                    // The nearest point of a full curve can lie past the axis.
                    shown(&curve.points[i]).then_some(i)
                });
                state.selected = i;
                if primary_drag_started && let Some(i) = i {
                    if let Some(snapshot) = pre_drag_curve {
                        ui.ctx().data_mut(|d| d.insert_temp(origin_id, snapshot));
                    }
                    register_escape_drag(ui.ctx(), id);
                    state.dragging = Some(CurveDrag {
                        point: i,
                        at: screen(held(curve.points[i])),
                        pointer: p,
                        fine,
                        top,
                    });
                }
            }
        }
    }
    if !suppress
        && response.dragged_by(egui::PointerButton::Primary)
        && let (Some(drag), Some(p)) = (state.dragging.as_mut(), pointer)
    {
        register_escape_drag(ui.ctx(), id);
        if fine && !drag.fine {
            let [vx, vy] = value(drag.at);
            let [px, py] = held(curve.points[drag.point]);
            let actual = screen([px, py]);
            if vx != px {
                drag.at.x = actual.x;
            }
            if vy != py {
                drag.at.y = actual.y;
            }
        }
        drag.fine = fine;
        let mut delta = p - drag.pointer;
        drag.pointer = p;
        if fine {
            delta *= CURVE_FINE_DRAG;
        }
        if vertical {
            delta.x = 0.;
        }
        drag.at += delta;
        let [x, y] = value(drag.at);
        // Shift keeps the input exactly, even where snapping would round it.
        let x = if vertical {
            curve.points[drag.point][0]
        } else {
            x
        };
        let to = keeping_above(curve.points[drag.point], [x, y], top);
        curve.move_point_to(drag.point, to, top.max(to[1]));
    }
    if response.drag_stopped() {
        state.dragging = None;
        clear_escape_drag(ui.ctx(), id);
        ui.ctx()
            .data_mut(|d| d.remove::<crate::color::curve::ToneCurve>(origin_id));
    }
    if !menu_open
        && response.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
        && let Some(i) = state.selected
        && curve.points.get(i).is_some_and(shown)
        && curve.remove(i)
    {
        state.selected = None;
        state.dragging = None;
    }
    let mut chosen = None;
    let linear = *curve == crate::color::curve::ToneCurve::default();
    // A context click on a point removed it; elsewhere it opens the menu.
    menu_at_pointer(&response, context && hit.is_none(), |ui| {
        chosen = curve_menu_items(ui, channel, !linear, menu);
    });
    curve_backdrop(ui, rect, histogram, channel, top);
    let on_curve = |x: f32| [x, curve.evaluate_to(x, top)];
    let color = curve_color(&palette, channel);
    // In HDR nothing holds the curve at the axes' end: it goes on out of the well.
    let drawn = if top > 1. { f32::MAX } else { top };
    let pts = (0..=256)
        .map(|i| {
            let x = i as f32 / 256. * top;
            screen([x, curve.evaluate_to(x, drawn)])
        })
        .collect();
    ui.painter()
        .with_clip_rect(rect.expand(1.))
        .add(egui::Shape::line(pts, Stroke::new(1.75, color)));
    // Hollow handles, filled once selected, haloed while under the pointer or
    // dragged by the Targeted Adjustment Tool.
    let targeted_point = targeted_point.filter(|i| *i < curve.points.len());
    for (i, p) in curve.points.iter().enumerate().filter(|(_, p)| shown(p)) {
        let p = screen(held(*p));
        let selected = state.selected == Some(i) || targeted_point == Some(i);
        let hovered = hit == Some(i)
            || state.dragging.is_some_and(|d| d.point == i)
            || targeted_point == Some(i);
        if hovered {
            ui.painter()
                .circle_filled(p, 9., color.gamma_multiply(0.18));
        }
        ui.painter().circle(
            p,
            if selected || hovered { 5. } else { 4.5 },
            if selected {
                color
            } else {
                palette.tone(Tone::DEEP)
            },
            Stroke::new(1.5, color),
        );
    }
    let on_axis = PhotoMarks {
        guide: marks.guide.map(|x| x / top),
        dot: marks.dot.map(|x| x / top),
    };
    draw_photo_marks(ui.painter(), rect, on_axis, color, |x| {
        screen(on_curve(x * top))
    });
    let readout = state
        .dragging
        .map(|d| held(curve.points[d.point]))
        .or_else(|| targeted_point.map(|i| held(curve.points[i])))
        .or_else(|| {
            pointer.filter(|p| rect.contains(*p)).map(|p| {
                let [x, _] = value(p);
                on_curve(x)
            })
        })
        .or_else(|| marks.dot.map(|x| on_curve(x.clamp(0., top))));
    if let Some([x, y]) = readout {
        curve_overlay(ui, rect, &format!("{:.0} → {:.0}", x * 255., y * 255.));
    }
    response
        .on_hover_cursor(if state.dragging.is_some() && vertical {
            egui::CursorIcon::ResizeVertical
        } else if state.dragging.is_some() {
            egui::CursorIcon::Grabbing
        } else if hit.is_some() {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Crosshair
        })
        .on_hover_text(CURVE_HINT);
    // The selected point's values, typed. The row stays while none is selected,
    // so selecting one never moves what lies below.
    ui.add_space(space::S);
    let mut point =
        (state.selected.map(|i| curve.points[i]).filter(shown)).map(|p| held(p).map(|v| v * 255.));
    let field = ui
        .allocate_ui_with_layout(
            Vec2::new(ui.available_width(), size::CONTROL),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let most = (top * 255.).round();
                let x = point_field(ui, "Input", most, point.as_mut().map(|p| &mut p[0]));
                ui.add_space(space::M);
                let y = point_field(ui, "Output", most, point.as_mut().map(|p| &mut p[1]));
                PointFieldResponse {
                    changed: x.changed || y.changed,
                    drag_started: x.drag_started || y.drag_started,
                    dragged: x.dragged || y.dragged,
                    drag_stopped: x.drag_stopped || y.drag_stopped,
                }
            },
        )
        .inner;
    if !suppress {
        if field.drag_started {
            ui.ctx()
                .data_mut(|d| d.insert_temp(origin_id, curve.clone()));
            register_escape_drag(ui.ctx(), id);
        } else if field.dragged {
            register_escape_drag(ui.ctx(), id);
        }
        if field.changed
            && let (Some(i), Some(point)) = (state.selected, point)
        {
            let to = keeping_above(curve.points[i], point.map(|v| v / 255.), top);
            curve.move_point_to(i, to, top.max(to[1]));
        }
    }
    if field.drag_stopped && !field.drag_started && !field.dragged && state.dragging.is_none() {
        clear_escape_drag(ui.ctx(), id);
        ui.ctx()
            .data_mut(|d| d.remove::<crate::color::curve::ToneCurve>(origin_id));
    }
    if state.dragging.is_some() || (field.dragged && !suppress) {
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx()
            .data_mut(|d| d.insert_temp(curve_drag_held_id(), pass));
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, state));
    chosen
}
/// Where a point at `from` moved to `to` goes, on axes that end at `top`. One whose output
/// lay above them is shown at their edge, and keeps it until it leaves the edge.
fn keeping_above(from: [f32; 2], to: [f32; 2], top: f32) -> [f32; 2] {
    let x = to[0].min(top);
    if from[1] > top && to[1] >= top {
        [x, from[1]]
    } else {
        [x, to[1].min(top)]
    }
}
/// Where the photo shows on a tone curve, as inputs: 0–1 over the parametric curve's axis,
/// and up to a point curve's top.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct PhotoMarks {
    /// The pixel under the pointer on the photo: a faint vertical guide.
    pub(in crate::app) guide: Option<f32>,
    /// A dot on the curve: the pixel under the pointer, or what a targeted drag
    /// took hold of, which stays put while the drag goes on.
    pub(in crate::app) dot: Option<f32>,
}
/// Draws `marks` over the curve drawn in `rect`; `on_curve` places an input on
/// it. The dot is solid, unlike a control point's hollow handle, so that it
/// doesn't read as one.
fn draw_photo_marks(
    painter: &egui::Painter,
    rect: Rect,
    marks: PhotoMarks,
    color: Color32,
    on_curve: impl Fn(f32) -> Pos2,
) {
    let painter = painter.with_clip_rect(rect.expand(6.));
    if let Some(x) = marks.guide {
        painter.vline(
            rect.left() + x.clamp(0., 1.) * rect.width(),
            rect.y_range(),
            Stroke::new(1., color.gamma_multiply(0.2)),
        );
    }
    if let Some(x) = marks.dot {
        let p = on_curve(x.clamp(0., 1.));
        painter.circle_filled(p, 6.5, color.gamma_multiply(0.22));
        painter.circle_filled(p, 3., color);
    }
}
/// The point curve's hover tip, with Alt named as the platform's keyboard does.
const CURVE_HINT: &str = if cfg!(target_os = "macos") {
    "Click to add a point (Option: on the line) · drag to move it (Shift: up and \
     down only, Option: finely) · double-click to remove it"
} else {
    "Click to add a point (Alt: on the line) · drag to move it (Shift: up and \
     down only, Alt: finely) · double-click to remove it"
};
/// The rows of the point curve's menu for `channel`, `changed` when that channel
/// differs from linear. Closes the menu on a choice and returns it.
pub(in crate::app) fn curve_menu_items(
    ui: &mut egui::Ui,
    channel: usize,
    changed: bool,
    menu: CurveMenu,
) -> Option<CurveMenuChoice> {
    let name = CURVE_CHANNEL_NAMES[channel];
    let paste = match menu.copied {
        Some(from) => format!("Paste {} Curve", CURVE_CHANNEL_NAMES[from]),
        None => "Paste Curve".into(),
    };
    menu_width(ui, 180.);
    let mut chosen = None;
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, choice| {
        if menu_item(ui, label, "", enabled, false) {
            chosen = Some(choice);
            ui.close();
        }
    };
    item(
        ui,
        &format!("Reset {name} Channel"),
        changed,
        CurveMenuChoice::ResetChannel,
    );
    item(
        ui,
        "Reset All Channels",
        menu.any_changed,
        CurveMenuChoice::ResetAll,
    );
    menu_separator(ui);
    item(
        ui,
        &format!("Copy {name} Curve"),
        true,
        CurveMenuChoice::Copy,
    );
    item(ui, &paste, menu.copied.is_some(), CurveMenuChoice::Paste);
    chosen
}
#[derive(Clone, Copy, Default)]
struct PointFieldResponse {
    changed: bool,
    drag_started: bool,
    dragged: bool,
    drag_stopped: bool,
}
/// A curve point's Input or Output, 0–255: a quiet caption and a number field,
/// blank and disabled while no point is selected.
fn point_field(
    ui: &mut egui::Ui,
    label: &str,
    most: f32,
    value: Option<&mut f32>,
) -> PointFieldResponse {
    let palette = theme::palette(ui.ctx());
    ui.label(
        egui::RichText::new(label)
            .size(text::SMALL)
            .color(palette.tone(Tone::MUTED)),
    );
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(space::XS, 0.);
        let widgets = &mut ui.visuals_mut().widgets;
        for (visuals, fill) in [
            (&mut widgets.inactive, Tone::FIELD),
            (&mut widgets.hovered, Tone::RAISED),
            (&mut widgets.active, Tone::RAISED),
            (&mut widgets.noninteractive, Tone::CARD),
        ] {
            visuals.weak_bg_fill = palette.tone(fill);
            visuals.bg_fill = palette.tone(fill);
            visuals.bg_stroke = Stroke::NONE;
            visuals.corner_radius = radius::CONTROL.into();
            visuals.expansion = 0.;
        }
        let size = Vec2::new(40., size::CONTROL);
        match value {
            Some(value) => {
                let response = named(
                    ui.add_sized(
                        size,
                        egui::DragValue::new(value)
                            .range(0. ..=most)
                            .update_while_editing(false)
                            .speed(1.)
                            .fixed_decimals(0),
                    ),
                    label,
                );
                PointFieldResponse {
                    changed: response.changed(),
                    drag_started: response.drag_started(),
                    dragged: response.dragged(),
                    drag_stopped: response.drag_stopped(),
                }
            }
            None => {
                ui.add_enabled_ui(false, |ui| {
                    ui.add_sized(size, egui::Button::new("–"));
                });
                PointFieldResponse::default()
            }
        }
    })
    .inner
}
/// The outer radius of a slider's hollow ring knob (11 pt diameter).
const SLIDER_KNOB: f32 = 5.5;
/// The knob's outer radius while hovered or dragged (13 pt diameter), which its
/// travel leaves room for.
const SLIDER_KNOB_HOVERED: f32 = SLIDER_KNOB + 1.;
/// Stroke width of a slider's hollow ring knob.
const SLIDER_KNOB_STROKE: f32 = 1.75;
/// Pointer distance past the neutral tick before catch-on-return arms.
const DETENT_ARM_PX: f32 = 6.;
/// Distance from the neutral tick within which returning drags or rail clicks
/// snap to the slider's neutral default.
const DETENT_CATCH_PX: f32 = 4.5;
/// Pointer distance from the neutral tick needed to release a caught detent.
const DETENT_ESCAPE_PX: f32 = 6.;
/// Distance from the neutral tick by which a released detent has smoothly
/// caught back up to the pointer, leaving zero value jump and zero lasting drift.
const DETENT_SYNC_PX: f32 = 18.;
/// State of the magnetic neutral detent during a [`SliderDrag`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum DragDetent {
    /// Moving freely 1:1 with the pointer.
    Free,
    /// Caught at the neutral tick while the pointer stays within
    /// [`DETENT_ESCAPE_PX`] of it.
    Caught,
    /// Released from [`Self::Caught`]: blends back to the raw pointer position
    /// over `DETENT_ESCAPE_PX..DETENT_SYNC_PX` so release neither jumps nor
    /// leaves the knob permanently offset from the cursor.
    CatchingUp,
}
fn detent_position(raw_at: f32, neutral: f32, detent: DragDetent) -> f32 {
    match detent {
        DragDetent::Free => raw_at,
        DragDetent::Caught => neutral,
        DragDetent::CatchingUp => {
            let offset = raw_at - neutral;
            let dist = offset.abs();
            if dist <= DETENT_ESCAPE_PX {
                neutral
            } else if dist >= DETENT_SYNC_PX {
                raw_at
            } else {
                let scale = DETENT_SYNC_PX / (DETENT_SYNC_PX - DETENT_ESCAPE_PX);
                neutral + offset.signum() * (dist - DETENT_ESCAPE_PX) * scale
            }
        }
    }
}
/// The space above a slider, parting it from the one before.
pub(in crate::app) const SLIDER_GAP: f32 = space::XS;
/// A slider's height: its label and value line, then its rail.
pub(in crate::app) const SLIDER_ROW: f32 = 28.;
/// The height of a slider's label and value line, above its rail.
pub(in crate::app) const SLIDER_LABEL: f32 = 14.;
/// Width of a slider's number field above its rail.
const SLIDER_VALUE_WIDTH: f32 = 52.;
/// A drag of a slider, along its rail or on its number. Along the rail the
/// knob follows the pointer's movement rather than its position, so Shift can
/// slow it mid-drag without a jump. One slider is dragged at a time, so the
/// window keeps one, under [`slider_drag_id`].
#[derive(Clone, Copy)]
struct SliderDrag {
    /// The slider, as the id of its row's `Ui`.
    slider: egui::Id,
    /// The value when the drag began, which Escape puts back.
    from: f32,
    /// Where on screen the knob would be without the rail's ends holding it;
    /// unused while the number is dragged.
    /// Kept unclamped during normal drags, so dragging past an end and back
    /// returns the knob to the pointer; re-anchored when Shift is pressed, so
    /// pulling back doesn't cross 10× the overshoot.
    at: f32,
    /// The pointer's x in the frame before.
    pointer: f32,
    /// Whether Shift was held in the frame before.
    fine: bool,
    /// Whether the drag has moved past [`DETENT_ARM_PX`] from neutral (or
    /// started past it) so returning to neutral catches the detent.
    armed: bool,
    /// Magnetic neutral detent state for the active drag.
    detent: DragDetent,
    /// The pass the slider last drew the drag in.
    pass: u64,
    cancel: DragCancel,
}
/// How far Escape has gone in cancelling a [`SliderDrag`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum DragCancel {
    /// The drag goes on.
    No,
    /// Escape was pressed this pass, for the slider to put its value back.
    Asked,
    /// The value is back; the slider ignores the pointer until it is let go.
    Done,
}
fn slider_drag_id() -> egui::Id {
    egui::Id::new("rawmakase-slider-drag")
}
fn slider_cancelled_id() -> egui::Id {
    egui::Id::new("rawmakase-slider-drag-cancelled")
}
fn slider_held_id() -> egui::Id {
    egui::Id::new("rawmakase-slider-held")
}
/// Takes an Escape pressed during a slider drag, before the frame's keys are
/// read, so that it cancels the drag and doesn't also close a tool, Masking
/// or the whole-window mode. egui itself drops the drag on Escape; the slider
/// puts its value back as it is drawn.
pub(in crate::app) fn take_slider_escape(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    let Some(mut drag) = ctx.data(|d| d.get_temp::<SliderDrag>(slider_drag_id())) else {
        return;
    };
    // Escape before the button is let go: the release may come in the same
    // frame, after it.
    let before_release = ctx.input(|i| {
        let escape = i.events.iter().position(|e| {
            matches!(
                e,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        });
        let release = i.events.iter().position(|e| {
            matches!(
                e,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                }
            )
        });
        match (escape, release) {
            (Some(escape), Some(release)) => escape < release,
            (Some(_), None) => i.pointer.primary_down(),
            (None, _) => false,
        }
    });
    // A drag the slider drew in the pass before: one whose slider is no longer
    // drawn holds nothing.
    if drag.cancel == DragCancel::No
        && drag.pass + 1 == pass
        && before_release
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        drag.cancel = DragCancel::Asked;
        ctx.data_mut(|d| d.insert_temp(slider_drag_id(), drag));
    }
}
/// Whether a drag that stopped this frame ended by letting go of a button,
/// and so is to be applied. egui also stops a drag on any Escape press in
/// the frame, with the button still down or let go in the same frame; this
/// reads the frame's input as egui received it, so an Escape that something
/// drawn earlier took (Shift+Escape dismissing the messages) still cancels.
pub(in crate::app) fn drag_released(i: &egui::InputState) -> bool {
    let escaped = i.raw.events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            }
        )
    });
    i.pointer.any_released() && !escaped
}
/// Whether a slider drag was cancelled with Escape in this pass, for the edit
/// frame to put back what else the drag changed with
/// [`crate::edit_session::EditSession::cancel_gesture`].
pub(in crate::app) fn slider_drag_cancelled(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(slider_cancelled_id())) == Some(pass)
}
/// Whether a slider rail or value field is held or dragged in this pass.
pub(in crate::app) fn slider_drag_active(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(slider_held_id())) == Some(pass)
}
const FOCUSED_CURVE_ID_KEY: &str = "rawmakase_focused_tone_curve";

fn curve_drag_held_id() -> egui::Id {
    egui::Id::new("rawmakase-curve-drag-held")
}
/// Whether a point curve canvas point or Input/Output DragValue is being dragged in this pass.
pub(in crate::app) fn curve_drag_active(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(curve_drag_held_id())) == Some(pass)
}
/// Whether a [`tone_curve_ui`] canvas currently holds keyboard focus, so mask
/// deletion (`Delete`/`Backspace`) defers to removing the selected curve point.
pub(in crate::app) fn tone_curve_has_focus(ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| {
        d.get_temp::<(Vec<egui::Id>, u64)>(egui::Id::new(FOCUSED_CURVE_ID_KEY))
            .is_some_and(|(ids, shown)| shown + 1 >= pass && ids.contains(&focused))
    })
}
/// Registers a custom control drag with [`take_slider_escape`] so pressing
/// Escape cancels the drag instead of leaking to tool/panel Escape handlers.
pub(in crate::app) fn register_escape_drag(ctx: &egui::Context, id: egui::Id) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        d.insert_temp(
            slider_drag_id(),
            SliderDrag {
                slider: id,
                from: 0.,
                at: 0.,
                pointer: 0.,
                fine: false,
                armed: false,
                detent: DragDetent::Free,
                pass,
                cancel: DragCancel::No,
            },
        );
    });
}
/// Clears a custom control drag registered with [`register_escape_drag`] when
/// it ends normally.
pub(in crate::app) fn clear_escape_drag(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|d| {
        if d.get_temp::<SliderDrag>(slider_drag_id())
            .is_some_and(|drag| drag.slider == id && drag.cancel == DragCancel::No)
        {
            d.remove::<SliderDrag>(slider_drag_id());
        }
    });
}
/// Checks whether Escape cancelled a custom control drag registered under `id`.
/// Returns `(just_cancelled_this_pass, suppress_pointer_until_release)`.
pub(in crate::app) fn check_escape_drag(ctx: &egui::Context, id: egui::Id) -> (bool, bool) {
    let pass = ctx.cumulative_pass_nr();
    let Some(mut drag) = ctx
        .data(|d| d.get_temp::<SliderDrag>(slider_drag_id()))
        .filter(|d| d.slider == id && d.cancel != DragCancel::No)
    else {
        return (false, false);
    };
    let just_cancelled = drag.cancel == DragCancel::Asked && drag.pass + 1 == pass;
    if just_cancelled {
        ctx.data_mut(|d| d.insert_temp(slider_cancelled_id(), pass));
    }
    drag.cancel = DragCancel::Done;
    if ctx.input(|i| i.pointer.primary_down()) {
        ctx.data_mut(|d| d.insert_temp(slider_drag_id(), drag));
    } else {
        ctx.data_mut(|d| d.remove::<SliderDrag>(slider_drag_id()));
    }
    (just_cancelled, true)
}
/// How much of the pointer's movement a Shift-dragged slider follows.
const SLIDER_FINE_DRAG: f32 = 0.1;
/// Lightroom-style slider. Normalized ranges within ±1 display as integers
/// (×100), matching Lightroom's numbers while the recipe keeps its units.
pub(in crate::app) fn slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
) {
    slider_with(ui, step, label, value, range, default, None, None);
}
/// What happened to a slider this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SliderEvent {
    None,
    /// Double-clicked back to its default.
    Reset,
    /// Shift-double-clicked, on a slider that offers it ([`SliderStyle::auto`]):
    /// its Auto value is asked for, and the value is left as it was.
    Auto,
    /// Its label clicked: the slider the Basic panel's keys step.
    LabelClicked,
    /// Its label held: the value is its default for this frame, for
    /// [`PeekScope`]'s owner to show and put back.
    Peeked,
    /// Its rail held down with Alt (Option), clicked or dragged: what Lightroom
    /// shows a slider's Alt view for, each frame it stays held.
    AltHeld,
}
/// A press on a slider's label released within this many seconds is a click, and
/// held longer is none. Only a press held longer peeks.
pub(in crate::app) const LABEL_CLICK: f64 = 0.2;
fn peek_scope_id() -> egui::Id {
    egui::Id::new("rawmakase-peek-scope")
}
/// While alive, the sliders drawn may peek at their defaults
/// ([`SliderEvent::Peeked`]), or not: a slider peeks only where whoever draws it
/// puts the edit back, so never unless asked to, and not one that sets a tool's
/// next stroke rather than the photo.
pub(in crate::app) struct PeekScope {
    ctx: egui::Context,
    before: bool,
}
impl PeekScope {
    pub(in crate::app) fn allow(ui: &egui::Ui) -> Self {
        Self::enter(ui, true)
    }
    pub(in crate::app) fn forbid(ui: &egui::Ui) -> Self {
        Self::enter(ui, false)
    }
    fn enter(ui: &egui::Ui, allowed: bool) -> Self {
        let before = peek_allowed(ui);
        ui.ctx()
            .data_mut(|d| d.insert_temp(peek_scope_id(), allowed));
        Self {
            ctx: ui.ctx().clone(),
            before,
        }
    }
}
impl Drop for PeekScope {
    fn drop(&mut self) {
        self.ctx
            .data_mut(|d| d.insert_temp(peek_scope_id(), self.before));
    }
}
/// Whether a slider drawn since the last [`take_peeked`] peeked, starting over.
pub(in crate::app) fn take_peeked(ui: &egui::Ui) -> bool {
    ui.ctx()
        .data_mut(|d| d.remove_temp(peeked_id()))
        .unwrap_or(false)
}
fn peeked_id() -> egui::Id {
    egui::Id::new("rawmakase-slider-peeked")
}
fn peek_allowed(ui: &egui::Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp(peek_scope_id()))
        .unwrap_or(false)
}
/// A slider label's last press.
#[derive(Clone, Copy, Debug)]
struct LabelHold {
    /// When the press began, until its release is seen.
    pressed: Option<f64>,
    /// When a press too long for a click last ended.
    ended: Option<f64>,
}
/// What a slider's label asks this frame. Held past [`LABEL_CLICK`], it peeks; the release of a press
/// longer than [`LABEL_CLICK`] is no click, and a press soon after no double-click,
/// so holding it again and again to compare never resets the slider.
fn label_event(ui: &egui::Ui, label: &egui::Response) -> SliderEvent {
    let id = label.id.with("hold");
    let last = ui.data(|d| d.get_temp::<LabelHold>(id));
    let (now, pressed_at, primary, focused, other_input) = ui.input(|i| {
        (
            i.time,
            i.pointer.press_start_time(),
            i.pointer.primary_down(),
            i.focused,
            // A key or a screen reader may edit the photo in this frame, which must
            // not be put back with the peek: such a frame is drawn without one.
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::AccessKitActionRequest(_)
                )
            }),
        )
    });
    let again = ui
        .ctx()
        .options(|o| o.input_options.max_double_click_delay + o.input_options.max_click_duration);
    let holding = primary && focused && label.is_pointer_button_down_on() && peek_allowed(ui);
    if holding && let Some(pressed_at) = pressed_at {
        let mut hold = last.unwrap_or(LabelHold {
            pressed: None,
            ended: None,
        });
        // A new press, whatever became of the last one's release.
        hold.pressed = Some(pressed_at);
        ui.data_mut(|d| d.insert_temp(id, hold));
        // A press no longer than a click shows nothing yet, so a click never
        // flashes the default. The repaint starts the peek even if nothing else
        // draws a frame while the button is held still.
        let held_for = now - pressed_at;
        if held_for <= LABEL_CLICK {
            ui.ctx()
                .request_repaint_after_secs((LABEL_CLICK - held_for) as f32 + 0.001);
            return SliderEvent::None;
        }
        if other_input {
            ui.ctx().request_repaint();
            return SliderEvent::None;
        }
        ui.ctx().data_mut(|d| d.insert_temp(peeked_id(), true));
        return SliderEvent::Peeked;
    }
    let mut ended = last.and_then(|hold| hold.ended);
    if let Some(mut hold) = last
        && let Some(pressed) = hold.pressed
        && !primary
    {
        hold.pressed = None;
        let long = now - pressed > LABEL_CLICK;
        if long {
            hold.ended = Some(now);
        }
        ended = hold.ended;
        ui.data_mut(|d| d.insert_temp(id, hold));
        if long {
            return SliderEvent::None;
        }
    }
    if label.double_clicked() && ended.is_none_or(|ended| now - ended > again) {
        SliderEvent::Reset
    } else if label.clicked() {
        SliderEvent::LabelClicked
    } else {
        SliderEvent::None
    }
}
/// Whether a slider shows a tick at its fill's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tick {
    Shown,
    Hidden,
}
/// Where a slider's fill starts, and whether it is marked.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FillOrigin {
    value: f32,
    tick: Tick,
}
/// A slider from zero up fills from zero, as Lightroom's Feather, Amount and Opacity
/// do, so a default in the middle doesn't make it look centred; a colored slider
/// whose default is its start (like Color Sat) needs no mark at the edge either. Any
/// other (one below zero, a colored one whose default lies inside its range like Temp,
/// or one with a neutral point like Levels' Midtone or Scale) fills from its default
/// and marks it.
fn fill_origin(start: f32, default: f32, coloured: bool) -> FillOrigin {
    if start != 0. || (coloured && default != start) {
        FillOrigin {
            value: default,
            tick: Tick::Shown,
        }
    } else {
        FillOrigin {
            value: start,
            tick: Tick::Hidden,
        }
    }
}
/// [`slider`] with its shown scale and a colored rail; the parameters are
/// those of a slider row, and `step` the edit's History name.
#[expect(clippy::too_many_arguments)]
pub(in crate::app) fn slider_with(
    ui: &mut egui::Ui,
    step: &mut StepName,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    display: Option<(f32, usize)>,
    gradient: Option<(Color32, Color32)>,
) -> SliderEvent {
    let style = SliderStyle {
        display,
        gradient,
        ..SliderStyle::default()
    };
    slider_styled(ui, step, label, value, range, default, style)
}
/// How a slider looks and moves beyond its label, range and default.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct SliderStyle<'a> {
    /// What screen readers call the slider when it shows no label of its own,
    /// as the upper end of Defringe's hue range under the lower one's label.
    pub name: Option<&'a str>,
    /// Shown scale and decimals, e.g. Sharpening's 0–150; picked from the range
    /// when `None`.
    pub display: Option<(f32, usize)>,
    /// A colored rail, from its left end to its right.
    pub gradient: Option<(Color32, Color32)>,
    /// How the rail's positions map to values: evenly in the value's
    /// reciprocal for Temp, which moves in mireds.
    pub scale: params::Scale,
    /// What dragging snaps to, as Exposure's 0.05 EV; typed values stay exact.
    pub drag_step: Option<f32>,
    /// What the number beside the rail steps by, in shown units: per arrow key
    /// while it is being typed in, per screen-reader step, and per point it is
    /// dragged. A 500th of the rail when `None`.
    pub number_step: Option<f32>,
    /// A hue wheel of 0–360° as the rail.
    pub hue_rail: bool,
    /// What a typed value may be, `(low, high)`, when wider than the rail: a
    /// descriptor's valid range, as Exposure's ±8 EV beside its ±5 rail. `None`
    /// keeps typing to the rail's range.
    pub typed: Option<(f32, f32)>,
    /// The label stands out: the slider the Basic panel's keys step, or the
    /// one Slider Keys moves.
    pub selected: bool,
    /// A Shift-double-click asks for Auto's value of this slider alone
    /// ([`SliderEvent::Auto`]), as on Lightroom's Basic sliders, rather than
    /// resetting it.
    pub auto: bool,
    /// What the slider shows in place of the photo while it is held with Alt
    /// (Option), for its tooltip: a tone slider's clipping, a Sharpening slider's
    /// grayscale view ([`SliderEvent::AltHeld`]).
    pub alt_view: Option<&'a str>,
}
/// The muted RGB color for a hue `h` (0–1) on a slider rail.
fn hue_rail_color(h: f32) -> Color32 {
    let c = crate::develop::color::hue_rgb(h);
    Color32::from_rgb(
        (c[0] * 180.) as u8,
        (c[1] * 180.) as u8,
        (c[2] * 180.) as u8,
    )
}
/// The Temp slider's rail, blue to yellow.
pub(in crate::app) const TEMPERATURE_GRADIENT: (Color32, Color32) = (
    Color32::from_rgb(74, 123, 182),
    Color32::from_rgb(194, 169, 93),
);
/// The Tint slider's rail, green to magenta.
pub(in crate::app) const TINT_GRADIENT: (Color32, Color32) = (
    Color32::from_rgb(91, 156, 112),
    Color32::from_rgb(165, 105, 158),
);
/// The slider for a develop setting, as its descriptor describes it.
pub(in crate::app) fn setting_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    id: ParameterId,
    value: &mut f32,
    default: f32,
) -> SliderEvent {
    keyed_setting_slider(ui, step, id, value, default, false, false)
}
/// [`setting_slider`] for a slider the Basic panel's keys step: its label stands
/// out while `selected`, and a click on it selects it. With `auto`, a
/// Shift-double-click asks for its Auto value ([`SliderStyle::auto`]).
pub(in crate::app) fn keyed_setting_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    id: ParameterId,
    value: &mut f32,
    default: f32,
    selected: bool,
    auto: bool,
) -> SliderEvent {
    let gradient = match id {
        ParameterId::Temperature | ParameterId::IncrementalTemperature => {
            Some(TEMPERATURE_GRADIENT)
        }
        ParameterId::Tint | ParameterId::IncrementalTint | ParameterId::ShadowTint => {
            Some(TINT_GRADIENT)
        }
        _ => None,
    };
    let alt_view = alt_view(id);
    let d = id.descriptor();
    let style = SliderStyle {
        alt_view,
        ..descriptor_style(d, gradient, selected, auto)
    };
    slider_styled(
        ui,
        step,
        d.label,
        value,
        d.interactive.clone(),
        default,
        style,
    )
}
/// What a setting's slider shows in place of the photo while it is held with Alt
/// (Option), for its tooltip: the panels show it on [`SliderEvent::AltHeld`], Basic's
/// tone sliders their clipping (`develop::clipping::threshold_side`) and Detail's
/// Sharpening sliders a grayscale view.
pub(in crate::app) fn alt_view(id: ParameterId) -> Option<&'static str> {
    match id {
        ParameterId::Exposure
        | ParameterId::Highlights
        | ParameterId::Whites
        | ParameterId::Shadows
        | ParameterId::Blacks => Some("show clipping alone"),
        ParameterId::SharpeningAmount
        | ParameterId::SharpeningRadius
        | ParameterId::SharpeningDetail
        | ParameterId::SharpeningMasking => Some("see it in gray"),
        _ => None,
    }
}
/// The slider for a mask's adjustment, as its descriptor describes it: its
/// label stands out while `selected`, the slider Slider Keys moves. `color_hue`
/// (0–1) tints [`LocalParameterId::ColorSaturation`]'s rail to match the mask's
/// chosen tint color.
pub(in crate::app) fn local_setting_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    id: LocalParameterId,
    value: &mut f32,
    default: f32,
    selected: bool,
    color_hue: f32,
) -> SliderEvent {
    let gradient = match id {
        LocalParameterId::Temperature => Some(TEMPERATURE_GRADIENT),
        LocalParameterId::Tint => Some(TINT_GRADIENT),
        LocalParameterId::ColorSaturation => Some((
            theme::palette(ui.ctx()).tone(Tone::OUTLINE_STRONG),
            hue_rail_color(color_hue),
        )),
        _ => None,
    };
    let hue_rail = matches!(id, LocalParameterId::Hue | LocalParameterId::ColorHue);
    descriptor_slider(
        ui,
        step,
        id.descriptor(),
        value,
        default,
        gradient,
        hue_rail,
        selected,
        false,
    )
}
#[expect(clippy::too_many_arguments)]
fn descriptor_slider<Id>(
    ui: &mut egui::Ui,
    step: &mut StepName,
    d: &params::Descriptor<Id>,
    value: &mut f32,
    default: f32,
    gradient: Option<(Color32, Color32)>,
    hue_rail: bool,
    selected: bool,
    auto: bool,
) -> SliderEvent {
    let style = SliderStyle {
        hue_rail,
        ..descriptor_style(d, gradient, selected, auto)
    };
    slider_styled(
        ui,
        step,
        d.label,
        value,
        d.interactive.clone(),
        default,
        style,
    )
}
/// How the slider for `d` looks and moves.
fn descriptor_style<Id>(
    d: &params::Descriptor<Id>,
    gradient: Option<(Color32, Color32)>,
    selected: bool,
    auto: bool,
) -> SliderStyle<'static> {
    SliderStyle {
        name: None,
        display: Some((d.display.scale, d.display.decimals)),
        gradient,
        scale: d.scale(),
        drag_step: d.drag_step,
        number_step: None,
        hue_rail: false,
        typed: Some((*d.valid.start(), *d.valid.end())),
        selected,
        auto,
        alt_view: None,
    }
}
/// How a slider's number field was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumberInput {
    /// Typed and entered: any value the setting may hold.
    Typed,
    /// Dragged, or stepped with the arrow keys: relative to the value before.
    Relative,
}
/// The value a number field entry gives, from `before`: a typed value within
/// `typed`; a relative one as dials and arrow keys move it, within `rail` and never
/// further out than it was.
fn number_input(
    input: NumberInput,
    before: f32,
    entered: f32,
    rail: std::ops::RangeInclusive<f32>,
    (typed_low, typed_high): (f32, f32),
) -> f32 {
    match input {
        NumberInput::Typed => entered.clamp(typed_low, typed_high),
        NumberInput::Relative => params::nudged(before, entered - before, rail),
    }
}
pub(in crate::app) fn slider_styled(
    ui: &mut egui::Ui,
    step: &mut StepName,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    style: SliderStyle<'_>,
) -> SliderEvent {
    let palette = theme::palette(ui.ctx());
    let SliderStyle {
        name,
        display,
        gradient,
        scale: rail_scale,
        drag_step: snap,
        number_step,
        hue_rail,
        typed,
        selected,
        auto,
        alt_view,
    } = style;
    // Shift as the last release of the primary button this frame had it, which ends
    // a double-click: Shift may be let go within the same frame.
    let shift = ui.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } => Some(modifiers.shift),
                _ => None,
            })
            .unwrap_or(i.modifiers.shift)
    });
    let mut event = SliderEvent::None;
    let start = *range.start();
    let end = *range.end();
    let span = end - start;
    // Typing takes any value the setting may hold; the rail and dragging the number
    // stay within the rail.
    let (typed_low, typed_high) = typed.unwrap_or((start, end));
    let (scale, decimals) = display.unwrap_or(if start >= -1. && end <= 1. {
        (100., 0)
    } else if span >= 100. {
        (1., 0)
    } else {
        (1., 2)
    });
    let signed = start < 0. && default == 0.;
    let origin = fill_origin(start, default, gradient.is_some());
    let to_rail = move |v: f32, rail: Rect| {
        let t = rail_scale.position(v, &(start..=end));
        egui::lerp(rail.left()..=rail.right(), t)
    };
    let from_rail = move |x: f32, rail: Rect| {
        let t = egui::remap_clamp(x, rail.left()..=rail.right(), 0. ..=1.);
        rail_scale.value_at(t, &(start..=end))
    };
    let before = *value;
    // Put back by Escape this frame: no History step is named for it.
    let mut cancelled = false;
    ui.push_id(label, |ui| {
        let pass = ui.ctx().cumulative_pass_nr();
        let drag = ui
            .data(|d| d.get_temp::<SliderDrag>(slider_drag_id()))
            .filter(|d| d.slider == ui.id());
        // Escaped: back where the drag began, and still until let go. Handled
        // before the number field draws so it shows the restored value in the
        // same frame as the knob. Only in the pass Escape came in, so a slider
        // drawn again later never puts back a stale value.
        let mut drag_cancelled = false;
        if let Some(mut drag) = drag
            && drag.cancel != DragCancel::No
        {
            if drag.cancel == DragCancel::Asked && drag.pass + 1 == pass {
                *value = drag.from;
                cancelled = true;
                ui.data_mut(|d| d.insert_temp(slider_cancelled_id(), pass));
            }
            drag.cancel = DragCancel::Done;
            if ui.input(|i| i.pointer.primary_down()) {
                ui.data_mut(|d| d.insert_temp(slider_drag_id(), drag));
            } else {
                ui.data_mut(|d| d.remove::<SliderDrag>(slider_drag_id()));
            }
            drag_cancelled = true;
        }
        ui.add_space(SLIDER_GAP);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), SLIDER_ROW), Sense::hover());
        let label_rect = Rect::from_min_max(
            row.min,
            Pos2::new(
                row.right() - SLIDER_VALUE_WIDTH - space::M,
                row.top() + SLIDER_LABEL,
            ),
        );
        // Drags too: egui forgets a press that can no longer be a click, held long or
        // moved, on a widget that senses clicks alone.
        let label_response =
            ui.interact(label_rect, ui.id().with("label"), Sense::click_and_drag());
        if !drag_cancelled {
            event = label_event(ui, &label_response);
            if event == SliderEvent::Reset && auto && shift {
                event = SliderEvent::Auto;
            }
            if matches!(event, SliderEvent::Reset | SliderEvent::Peeked) {
                *value = default.clamp(start, end);
            }
        }
        let value_rect = Rect::from_min_max(
            Pos2::new(row.right() - SLIDER_VALUE_WIDTH, row.top()),
            Pos2::new(row.right(), row.top() + SLIDER_LABEL),
        );
        // Expand vertically by 2 pt when inline text editing so the 11 pt
        // TextEdit and its cursor never clip inside the 14 pt label line.
        let value_edit_rect = value_rect.expand2(Vec2::new(0., space::XXS));
        let mut displayed = *value * scale;
        // The arrow keys step a focused number; egui's DragValue consumes them while
        // it draws, so they are read before. A screen reader steps it with
        // accessibility actions instead, which reach it without focus.
        let arrows = ui.input(|i| {
            [
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
            ]
            .into_iter()
            .any(|key| i.key_pressed(key))
        });
        let assistive_step = ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::AccessKitActionRequest(request)
                        if matches!(
                            request.action,
                            egui::accesskit::Action::Increment | egui::accesskit::Action::Decrement
                        )
                )
            })
        });
        let is_modified = |v: f32| (v - default).abs() > span * 1e-4;
        let row_hovered = ui.is_enabled() && ui.rect_contains_pointer(row);
        let rail_dragging = drag.is_some_and(|d| d.cancel == DragCancel::No)
            && ui.input(|i| i.pointer.primary_down());
        let parent_clip = ui.clip_rect();
        // A fixed field that fits the widest value ("50000", "+5.00"): typing or
        // dragging never widens it over the rail.
        let (value_response, editing) = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .max_rect(value_edit_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                |ui| {
                    // DragValue keys its editing on the next automatic id.
                    let editing = ui.memory(|m| m.has_focus(ui.next_auto_id()));
                    ui.set_clip_rect(
                        (if editing { value_edit_rect } else { value_rect }).intersect(parent_clip),
                    );
                    ui.style_mut().override_font_id = Some(egui::FontId::proportional(text::SMALL));
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = Vec2::new(0., SLIDER_LABEL);
                    spacing.button_padding = Vec2::ZERO;
                    let value_active =
                        is_modified(*value) || row_hovered || rail_dragging || editing || selected;
                    let value_tone = if !ui.is_enabled() {
                        Tone::DISABLED
                    } else if editing || rail_dragging {
                        Tone::STRONG
                    } else if value_active {
                        Tone::TEXT
                    } else {
                        Tone::MUTED
                    };
                    // Keep the value quiet until it is modified, hovered or edited.
                    let widgets = &mut ui.visuals_mut().widgets;
                    for (state, fill) in [
                        (&mut widgets.inactive, Tone::CARD),
                        (&mut widgets.hovered, Tone::FIELD),
                    ] {
                        state.bg_fill = palette.tone(fill);
                        state.weak_bg_fill = palette.tone(fill);
                    }
                    widgets.inactive.bg_fill = Color32::TRANSPARENT;
                    widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    widgets.inactive.bg_stroke = Stroke::NONE;
                    widgets.inactive.fg_stroke.color = palette.tone(value_tone);
                    widgets.hovered.fg_stroke.color = palette.tone(Tone::STRONG);
                    widgets.active.fg_stroke.color = palette.tone(Tone::STRONG);
                    widgets.noninteractive.fg_stroke.color = palette.tone(Tone::DISABLED);
                    // Typed into, the number is a field the width of its slot and
                    // slightly taller than the label line so its cursor never clips.
                    if editing {
                        let spacing = ui.spacing_mut();
                        spacing.interact_size =
                            Vec2::new(SLIDER_VALUE_WIDTH, SLIDER_LABEL + space::XXS);
                        spacing.button_padding = Vec2::new(space::S, 0.);
                        let visuals = ui.visuals_mut();
                        visuals.text_edit_bg_color = Some(palette.tone(Tone::FIELD));
                        visuals.override_text_color = Some(palette.tone(Tone::STRONG));
                        // No outline: the fill marks the field. The stroke's color is
                        // also the selected text's, so it stays the theme's.
                        visuals.selection.stroke.width = 0.;
                        visuals.text_cursor.stroke.width = 1.5;
                        for state in [
                            &mut visuals.widgets.inactive,
                            &mut visuals.widgets.hovered,
                            &mut visuals.widgets.active,
                        ] {
                            state.corner_radius = radius::CONTROL.into();
                            state.expansion = 0.;
                        }
                    }
                    let response = named(
                        ui.add(
                            // An imported value beyond the range shows as it is, rather
                            // than being clamped by drawing it.
                            egui::DragValue::new(&mut displayed)
                                .range(typed_low * scale..=typed_high * scale)
                                .clamp_existing_to_range(false)
                                .speed(number_step.unwrap_or(span * scale / 500.))
                                .custom_formatter(move |v, _| format_value(v, decimals, signed))
                                // NaN parses, but egui's limits would make it a range end.
                                .custom_parser(|s| {
                                    s.trim()
                                        .trim_start_matches('+')
                                        .parse()
                                        .ok()
                                        .filter(|n: &f64| !n.is_nan())
                                }),
                        ),
                        name.unwrap_or(label),
                    );
                    (response, editing)
                },
            )
            .inner;
        if !drag_cancelled && value_response.changed() {
            // Dragging the number, the arrow keys stepping it while it has focus, or a
            // screen reader stepping it, move it relative to where it was; anything
            // else was typed.
            let stepped = (value_response.has_focus() && arrows) || assistive_step;
            let input = if value_response.dragged() || stepped {
                NumberInput::Relative
            } else {
                NumberInput::Typed
            };
            *value = number_input(
                input,
                before,
                displayed / scale,
                start..=end,
                (typed_low, typed_high),
            );
        }
        // Dragging the number is a drag Escape puts back, as one of the rail is.
        if !drag_cancelled && value_response.dragged() {
            let started = value_response.drag_started();
            let mut drag = ui
                .data(|d| d.get_temp::<SliderDrag>(slider_drag_id()))
                .filter(|d| d.slider == ui.id() && !started)
                .unwrap_or(SliderDrag {
                    slider: ui.id(),
                    from: before,
                    at: 0.,
                    pointer: 0.,
                    fine: false,
                    armed: false,
                    detent: DragDetent::Free,
                    pass: 0,
                    cancel: DragCancel::No,
                });
            if drag.cancel == DragCancel::No {
                drag.pass = ui.ctx().cumulative_pass_nr();
                ui.data_mut(|d| d.insert_temp(slider_drag_id(), drag));
            }
        }
        let area = Rect::from_min_max(Pos2::new(row.left(), row.top() + SLIDER_LABEL), row.max);
        let response = ui.interact(area, ui.id().with("rail"), Sense::click_and_drag());
        let rail = Rect::from_min_max(
            Pos2::new(area.left(), area.center().y - 1.),
            Pos2::new(area.right(), area.center().y + 1.),
        );
        // The knob stays on the rail, as in Lightroom: its centre travels a
        // hovered knob's radius in from either end, so even enlarged it never
        // passes the rail's ends, the label or the value.
        let travel = rail.shrink2(Vec2::new(SLIDER_KNOB_HOVERED, 0.));
        if hue_rail {
            let mut mesh = egui::Mesh::default();
            // The hues lie where the knob's centre picks them; the ends past its
            // travel continue red, where the circle closes.
            for cap in [
                Rect::from_x_y_ranges(rail.left()..=travel.left(), rail.y_range()),
                Rect::from_x_y_ranges(travel.right()..=rail.right(), rail.y_range()),
            ] {
                ui.painter().rect_filled(cap, 0., hue_rail_color(0.));
            }
            for sector in 0..6 {
                let left = egui::lerp(travel.left()..=travel.right(), sector as f32 / 6.);
                let right = egui::lerp(travel.left()..=travel.right(), (sector + 1) as f32 / 6.);
                let a = hue_rail_color(sector as f32 / 6.);
                let b = hue_rail_color((sector + 1) as f32 / 6.);
                let first = mesh.vertices.len() as u32;
                mesh.colored_vertex(Pos2::new(left, rail.top()), a);
                mesh.colored_vertex(Pos2::new(right, rail.top()), b);
                mesh.colored_vertex(Pos2::new(right, rail.bottom()), b);
                mesh.colored_vertex(Pos2::new(left, rail.bottom()), a);
                mesh.add_triangle(first, first + 1, first + 2);
                mesh.add_triangle(first, first + 2, first + 3);
            }
            ui.painter().add(mesh);
        } else if let Some((a, b)) = gradient {
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(rail.left_top(), a);
            mesh.colored_vertex(rail.right_top(), b);
            mesh.colored_vertex(rail.right_bottom(), b);
            mesh.colored_vertex(rail.left_bottom(), a);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            ui.painter().add(mesh);
        } else {
            ui.painter()
                .rect_filled(rail, radius::SMALL, palette.tone(Tone::OUTLINE));
        }
        // A tick where a centred slider rests, or a colored one's default (Temp's As
        // Shot); a slider from zero up, like Feather, fills from its left end.
        let has_detent = origin.tick == Tick::Shown;
        let neutral = to_rail(origin.value, travel);
        let mut caught_detent = false;
        if drag_cancelled {
            // Handled above before the number field drew.
        } else if response.double_clicked() && auto && shift {
            event = SliderEvent::Auto;
        } else if response.double_clicked() {
            *value = default.clamp(start, end);
            event = SliderEvent::Reset;
        // A Shift-click on a slider that offers Auto leaves the knob where it is: it
        // may be the first half of a Shift-double-click, which should make Auto's
        // step alone.
        } else if (response.dragged() || response.clicked() && !(auto && shift))
            && let Some(p) = response.interact_pointer_pos()
        {
            let fine = ui.input(|i| i.modifiers.shift);
            let knob = to_rail(*value, travel);
            let on_knob = |x: f32| (x - knob).abs() <= SLIDER_KNOB_HOVERED;
            // A press on the knob holds it where it is; one beside it jumps it there.
            let grab = |x: f32| if on_knob(x) { knob } else { x };
            let mut snapped_to_origin = false;
            let at = if response.dragged() {
                let mut drag = drag
                    .filter(|_| !response.drag_started())
                    .unwrap_or_else(|| {
                        let press_x = ui.input(|i| i.pointer.press_origin()).map_or(p.x, |o| o.x);
                        let jumped_to_detent = has_detent
                            && !fine
                            && !on_knob(press_x)
                            && (press_x - neutral).abs() <= DETENT_CATCH_PX;
                        let start_at = grab(press_x);
                        SliderDrag {
                            slider: ui.id(),
                            from: before,
                            at: start_at,
                            pointer: press_x,
                            fine: false,
                            armed: has_detent
                                && !jumped_to_detent
                                && (start_at - neutral).abs() > DETENT_ARM_PX,
                            detent: if jumped_to_detent {
                                DragDetent::Caught
                            } else {
                                DragDetent::Free
                            },
                            pass,
                            cancel: DragCancel::No,
                        }
                    });
                if fine && !drag.fine {
                    let current = detent_position(drag.at, neutral, drag.detent);
                    drag.at = current.clamp(travel.left(), travel.right());
                    drag.detent = DragDetent::Free;
                }
                let delta = p.x - drag.pointer;
                drag.pointer = p.x;
                let prev_at = drag.at;
                if fine {
                    drag.detent = DragDetent::Free;
                    drag.at += delta * SLIDER_FINE_DRAG;
                    drag.armed = has_detent && (drag.at - neutral).abs() > DETENT_ARM_PX;
                } else {
                    drag.at += delta;
                    if has_detent {
                        let dist = (drag.at - neutral).abs();
                        match drag.detent {
                            DragDetent::Caught => {
                                if dist > DETENT_ESCAPE_PX {
                                    drag.detent = if dist >= DETENT_SYNC_PX {
                                        drag.armed = true;
                                        DragDetent::Free
                                    } else {
                                        drag.armed = false;
                                        DragDetent::CatchingUp
                                    };
                                }
                            }
                            DragDetent::CatchingUp => {
                                if dist <= DETENT_ESCAPE_PX {
                                    drag.detent = DragDetent::Caught;
                                } else if dist >= DETENT_SYNC_PX {
                                    drag.detent = DragDetent::Free;
                                    drag.armed = true;
                                }
                            }
                            DragDetent::Free => {
                                let crossed = (prev_at < neutral && drag.at >= neutral)
                                    || (prev_at > neutral && drag.at <= neutral);
                                let approaching = dist < (prev_at - neutral).abs();
                                if drag.armed
                                    && delta != 0.
                                    && dist <= DETENT_ESCAPE_PX
                                    && (crossed || (approaching && dist <= DETENT_CATCH_PX))
                                {
                                    drag.detent = DragDetent::Caught;
                                } else if dist > DETENT_ARM_PX {
                                    drag.armed = true;
                                }
                            }
                        }
                    }
                }
                drag.fine = fine;
                drag.pass = pass;
                let effective_at = detent_position(drag.at, neutral, drag.detent);
                if drag.detent == DragDetent::Caught {
                    snapped_to_origin = true;
                    caught_detent = true;
                }
                ui.data_mut(|d| d.insert_temp(slider_drag_id(), drag));
                effective_at
            } else if has_detent
                && !fine
                && !on_knob(p.x)
                && (p.x - neutral).abs() <= DETENT_CATCH_PX
            {
                snapped_to_origin = true;
                neutral
            } else {
                grab(p.x)
            };
            if snapped_to_origin {
                *value = origin.value.clamp(start, end);
            } else if at != knob {
                let v = from_rail(at, travel);
                let v = snap.map_or(v, |snap| (v / snap).round() * snap);
                *value = v.clamp(start, end);
            }
        } else if let Some(nudge) = hovered_nudge(ui, row) {
            // Lightroom's keys over a hovered slider: Up and Down move it by its
            // smallest shown step, ten with Shift.
            let unit = snap.unwrap_or(10f32.powi(-(decimals as i32)) / scale);
            *value = crate::model::params::nudged(*value, nudge * unit, start..=end);
        }
        if drag.is_some_and(|d| d.cancel == DragCancel::No)
            && !response.dragged()
            && !value_response.dragged()
        {
            ui.data_mut(|d| d.remove::<SliderDrag>(slider_drag_id()));
        }
        if !drag_cancelled
            && response.enabled()
            && ui.input(|i| i.pointer.primary_down())
            && (response.is_pointer_button_down_on()
                || response.dragged()
                || value_response.is_pointer_button_down_on()
                || value_response.dragged())
        {
            ui.data_mut(|d| d.insert_temp(slider_held_id(), pass));
        }
        // A disabled slider (Before alone) keeps a press it had, but shows no view.
        if !drag_cancelled
            && event == SliderEvent::None
            && response.enabled()
            && response.is_pointer_button_down_on()
            && ui.input(|i| i.focused && i.pointer.primary_down() && i.modifiers.alt)
        {
            event = SliderEvent::AltHeld;
        }
        let modified = is_modified(*value);
        let row_active = modified
            || response.hovered()
            || response.dragged()
            || label_response.hovered()
            || value_response.hovered()
            || value_response.dragged()
            || editing;
        let label_pos = label_rect.left_center();
        let font = egui::FontId::proportional(text::SMALL);
        if selected {
            // A lit label marks the slider the keys step, as in Lightroom.
            let galley =
                ui.painter()
                    .layout_no_wrap(label.to_string(), font, palette.tone(Tone::BRIGHT));
            let text = egui::Align2::LEFT_CENTER.anchor_size(label_pos, galley.size());
            ui.painter().rect_filled(
                text.expand2(Vec2::new(3., 1.)),
                2.,
                palette.tone(Tone::PRESSED),
            );
            ui.painter()
                .galley(text.min, galley, palette.tone(Tone::BRIGHT));
        } else {
            let label_tone = if !ui.is_enabled() {
                Tone::DISABLED
            } else if response.dragged() || value_response.dragged() || editing {
                Tone::STRONG
            } else if row_active {
                Tone::TEXT
            } else {
                Tone::SECONDARY
            };
            ui.painter().text(
                label_pos,
                egui::Align2::LEFT_CENTER,
                label,
                font,
                palette.tone(label_tone),
            );
        }
        let x = to_rail(*value, travel);
        if gradient.is_none() && !hue_rail {
            // A fill from a range end starts at the rail's end, not where the
            // knob's travel does, so no gap shows there.
            let from = if neutral <= travel.left() {
                rail.left()
            } else if neutral >= travel.right() {
                rail.right()
            } else {
                neutral
            };
            if (from - x).abs() > 0.5 {
                ui.painter().rect_filled(
                    Rect::from_x_y_ranges(from.min(x)..=from.max(x), rail.y_range()),
                    radius::SMALL,
                    palette.tone(Tone::LABEL),
                );
            }
        }
        if has_detent {
            // When caught in the magnetic detent, brighten and extend the
            // tick past the hovered ring so its tips confirm the snap clearly.
            let half = if caught_detent {
                SLIDER_KNOB_HOVERED + 2.
            } else {
                4.
            };
            ui.painter().line_segment(
                [
                    Pos2::new(neutral, area.center().y - half),
                    Pos2::new(neutral, area.center().y + half),
                ],
                Stroke::new(
                    if caught_detent { 1.5 } else { 1. },
                    palette.tone(if caught_detent {
                        Tone::BRIGHT
                    } else {
                        Tone::DISABLED
                    }),
                ),
            );
        }
        let center = Pos2::new(x, area.center().y);
        let knob_outer = if response.hovered() || response.dragged() {
            SLIDER_KNOB_HOVERED
        } else {
            SLIDER_KNOB
        };
        let knob_fill = palette.tone(if caught_detent {
            Tone::HOVER
        } else {
            Tone::WINDOW
        });
        let knob_stroke = palette.tone(if !ui.is_enabled() {
            Tone::DISABLED
        } else if response.hovered() || response.dragged() {
            Tone::BRIGHT
        } else if modified {
            Tone::TEXT
        } else {
            Tone::SECONDARY
        });
        ui.painter().circle(
            center,
            knob_outer - SLIDER_KNOB_STROKE / 2.,
            knob_fill,
            Stroke::new(SLIDER_KNOB_STROKE, knob_stroke),
        );
        let auto_tip = if auto {
            " · Shift-double-click for its Auto value"
        } else {
            ""
        };
        let alt = if cfg!(target_os = "macos") {
            "Option"
        } else {
            "Alt"
        };
        let alt_tip = alt_view.map_or(String::new(), |view| format!(" · {alt}-drag to {view}"));
        // Not while the slider is held: it would cover the values below as they change.
        if response.is_pointer_button_down_on() || response.dragged() {
            return;
        }
        response.on_hover_text(if peek_allowed(ui) {
            format!(
                "Drag to adjust (Shift: finely, Esc: cancel){alt_tip} · double-click to \
                 reset{auto_tip} · hold the name to see it at its default. Drag or type the \
                 number for precise edits."
            )
        } else {
            format!(
                "Drag to adjust (Shift: finely, Esc: cancel){alt_tip} · double-click to \
                 reset{auto_tip}. Drag or type the number for precise edits."
            )
        });
    });
    if *value != before && !cancelled {
        let context = edit_context(ui);
        let name = if label.is_empty() {
            context
        } else if matches!(
            context.as_str(),
            "" | "Basic" | "Tone" | "Presence" | "Tone Curve"
        ) {
            label.to_string()
        } else {
            format!("{context} {label}")
        };
        let shown = format_value(f64::from(*value * scale), decimals, signed);
        step.name(name, shown);
    }
    event
}
/// Steps the Up and Down keys ask of the slider in `row` this frame: +1 or −1 each,
/// ×10 with Shift. Only while the slider is enabled, the pointer is over the row and no text field (a
/// slider's number being typed, a search) has the keyboard, which keeps the keys;
/// Left and Right stay with photo navigation, and scrolling never moves a slider.
fn hovered_nudge(ui: &egui::Ui, row: Rect) -> Option<f32> {
    if !ui.is_enabled()
        || !ui.rect_contains_pointer(row)
        || ui.ctx().text_edit_focused()
        || ui.input(|i| i.pointer.any_down())
    {
        return None;
    }
    let nudge = ui.input_mut(|i| {
        let mut nudge = 0.;
        // Only plain and Shift+Up/Down nudge a hovered slider; Alt+Up/Down is
        // reserved for switching Develop's Edit categories.
        i.events.retain(|event| {
            if let egui::Event::Key {
                key: key @ (egui::Key::ArrowUp | egui::Key::ArrowDown),
                pressed: true,
                modifiers,
                ..
            } = event
                && !modifiers.alt
                && !modifiers.command
                && !modifiers.ctrl
            {
                let size = if modifiers.shift { 10. } else { 1. };
                nudge += if *key == egui::Key::ArrowUp {
                    size
                } else {
                    -size
                };
                return false;
            }
            true
        });
        nudge
    });
    (nudge != 0.).then_some(nudge)
}
/// Size of a segmented control: the track's height and the label size.
pub(in crate::app) struct SegmentStyle {
    height: f32,
    font: f32,
}
/// The Library/Develop switcher in the top bar.
pub(in crate::app) const TOP_BAR_SEGMENTS: SegmentStyle = SegmentStyle {
    height: 28.,
    font: 13.,
};
/// Toolbar controls, as tall as the toolbar buttons.
const TOOLBAR_SEGMENTS: SegmentStyle = SegmentStyle {
    height: 32.,
    font: 12.,
};
/// Height of compact segmented controls; fields beside them use it too so
/// their edges line up.
pub(in crate::app) const COMPACT_SEGMENT_HEIGHT: f32 = size::CONTROL;
/// Panel and filter controls.
const COMPACT_SEGMENTS: SegmentStyle = SegmentStyle {
    height: COMPACT_SEGMENT_HEIGHT,
    font: 11.,
};
/// Segmented control sized to its labels: equal-width segments, so switching
/// never moves a label. `selected` None shows no active segment.
pub(in crate::app) fn segment_bar<const N: usize>(
    ui: &mut egui::Ui,
    labels: [&str; N],
    selected: Option<usize>,
    style: &SegmentStyle,
) -> [egui::Response; N] {
    let width = segments_width(ui, &labels, style);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, style.height.max(28.)), Sense::hover());
    segment_track(ui, rect, response.id, &labels, selected, style)
        .try_into()
        .expect("one response per label")
}
/// Corner radius for a control of this height, shared by segmented
/// controls and action buttons so they read as one family.
fn control_radius(height: f32) -> f32 {
    (height * 0.27).round()
}
/// Padding each side of a label: roomy when there is space, never below the
/// minimum.
const SEGMENT_PADDING: f32 = space::L;
const SEGMENT_MIN_PADDING: f32 = space::M;
/// What the padding gives way to, at the smaller label size, before the
/// control grows wider than its place (and past the panel holding it).
const SEGMENT_TIGHT_PADDING: f32 = space::XS;
/// The pill's gap to the track.
const SEGMENT_INSET: f32 = space::XXS;
fn label_widths(ui: &egui::Ui, labels: &[&str], font: f32) -> Vec<f32> {
    let white = theme::palette(ui.ctx()).tone(Tone::BRIGHT);
    labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap((*label).into(), egui::FontId::proportional(font), white)
                .size()
                .x
        })
        .collect()
}
/// A roomy track: equal segments as wide as the widest label plus padding.
fn segments_width(ui: &egui::Ui, labels: &[&str], style: &SegmentStyle) -> f32 {
    let widest = label_widths(ui, labels, style.font)
        .into_iter()
        .fold(0., f32::max);
    labels.len() as f32 * (widest + 2. * SEGMENT_PADDING) + 2. * SEGMENT_INSET
}
/// The narrowest track: each segment only as wide as its own label, at the
/// label size one point down, with the tightest padding.
fn tightest_segments_width(ui: &egui::Ui, labels: &[&str], style: &SegmentStyle) -> f32 {
    label_widths(ui, labels, style.font - 1.)
        .into_iter()
        .map(|width| width + 2. * SEGMENT_TIGHT_PADDING)
        .sum::<f32>()
        + 2. * SEGMENT_INSET
}
/// Segment widths and label size for a track `inner` wide: equal widths when
/// every label gets its minimum padding, else each label's own width with the
/// leftover shared out, at a point smaller if even that does not fit, with
/// the padding narrowed as far as the tightest.
fn segment_layout(
    ui: &egui::Ui,
    labels: &[&str],
    style: &SegmentStyle,
    inner: f32,
) -> (Vec<f32>, f32) {
    let count = labels.len().max(1) as f32;
    for font in [style.font, style.font - 1.] {
        let widths = label_widths(ui, labels, font);
        let widest = widths.iter().copied().fold(0., f32::max);
        if inner / count >= widest + 2. * SEGMENT_MIN_PADDING {
            return (vec![inner / count; labels.len()], font);
        }
        let labels_width: f32 = widths.iter().sum();
        let needed = labels_width + count * 2. * SEGMENT_MIN_PADDING;
        if needed <= inner || font < style.font {
            let padding = ((inner - labels_width) / (2. * count))
                .clamp(SEGMENT_TIGHT_PADDING, SEGMENT_MIN_PADDING);
            let extra = (inner - labels_width - count * 2. * padding).max(0.) / count;
            let widths = widths.iter().map(|w| w + 2. * padding + extra).collect();
            return (widths, font);
        }
    }
    unreachable!("the smaller font always returns")
}
/// The shared look of every segmented control: a dark track holding
/// segments sized to their labels, with a raised pill that slides to the
/// selected one while the labels cross-fade, like Claude's view switcher.
fn segment_track(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    labels: &[&str],
    selected: Option<usize>,
    style: &SegmentStyle,
) -> Vec<egui::Response> {
    let palette = theme::palette(ui.ctx());
    let inset = SEGMENT_INSET;
    let radius = control_radius(style.height);
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), style.height));
    // Visible on the dark side panels as on lighter surfaces, so the pill
    // sits inside a track as wide as the control.
    ui.painter().rect(
        track,
        radius,
        palette.tone(Tone::BAR),
        Stroke::new(1., palette.tone(Tone::FIELD)),
        egui::StrokeKind::Inside,
    );
    let (widths, font) = segment_layout(ui, labels, style, track.width() - 2. * inset);
    let starts: Vec<f32> = widths
        .iter()
        .scan(inset, |x, width| {
            let start = *x;
            *x += width;
            Some(start)
        })
        .collect();
    // A fractional position lies between two segments while the pill slides.
    let segment = |position: f32| {
        let last = widths.len().saturating_sub(1);
        let (low, high) = (
            (position.floor() as usize).min(last),
            (position.ceil() as usize).min(last),
        );
        let t = position - position.floor();
        let left = starts[low] + (starts[high] - starts[low]) * t;
        let width = widths[low] + (widths[high] - widths[low]) * t;
        Rect::from_min_size(
            track.min + Vec2::new(left, inset),
            Vec2::new(width, track.height() - 2. * inset),
        )
    };
    // Glide from where the pill was when the selection changed, easing out.
    let target = selected.unwrap_or(0) as f32;
    let linear = ui.ctx().animate_value_with_time(id, target, 0.18);
    let start_id = id.with("start");
    let (last, start) = ui
        .ctx()
        .data(|data| data.get_temp::<(f32, f32)>(start_id))
        .unwrap_or((target, target));
    let start = if last == target { start } else { linear };
    ui.ctx()
        .data_mut(|data| data.insert_temp(start_id, (target, start)));
    let position = if target == start {
        target
    } else {
        let progress = ((linear - start) / (target - start)).clamp(0., 1.);
        start + egui::emath::easing::cubic_out(progress) * (target - start)
    };
    let enabled = ui.is_enabled();
    let responses: Vec<_> = (0..labels.len())
        .map(|index| {
            ui.interact(
                segment(index as f32),
                id.with(("segment", index)),
                Sense::click(),
            )
        })
        .collect();
    for (index, response) in responses.iter().enumerate() {
        if selected != Some(index) && enabled && response.hovered() {
            ui.painter().rect_filled(
                segment(index as f32),
                radius - inset,
                palette.tone(Tone::FIELD),
            );
        }
    }
    if selected.is_some() {
        ui.painter().rect(
            segment(position),
            radius - inset,
            palette.tone(Tone::HOVER),
            Stroke::new(1., palette.tone(Tone::PRESSED)),
            egui::StrokeKind::Inside,
        );
    }
    // Centre on the font's cap height (shared across every segment so baselines
    // match) rather than the full line box, whose ascent headroom sits above
    // capitals and would otherwise push labels low inside the pill.
    let cap = ui.painter().layout_no_wrap(
        "H".into(),
        egui::FontId::proportional(font),
        palette.tone(Tone::BRIGHT),
    );
    let cap_center = if cap.mesh_bounds.is_finite() {
        cap.mesh_bounds.center().y
    } else {
        cap.size().y / 2.
    };
    for (index, label) in labels.iter().enumerate() {
        let rect = segment(index as f32);
        // How much of the pill sits under this label.
        let weight = match selected {
            Some(_) => 1. - (position - index as f32).abs().min(1.),
            None => 0.,
        };
        let color = if enabled {
            palette
                .tone(Tone::SECONDARY)
                .lerp_to_gamma(palette.tone(Tone::BRIGHT), weight)
        } else {
            palette.tone(Tone::PRESSED)
        };
        let text = ui.painter().layout_no_wrap(
            (*label).into(),
            egui::FontId::proportional(font),
            palette.tone(Tone::BRIGHT),
        );
        ui.painter().galley_with_override_text_color(
            Pos2::new(
                rect.center().x - text.size().x / 2.,
                rect.center().y - cap_center,
            ),
            text,
            color,
        );
    }
    responses
        .into_iter()
        .zip(labels)
        .enumerate()
        .map(|(index, (response, label))| {
            // A screen reader hears each option as a radio button, by its label, and
            // which one is set: it sees no text painted on it.
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::RadioButton,
                    enabled,
                    selected == Some(index),
                    *label,
                )
            });
            if enabled {
                response.on_hover_cursor(egui::CursorIcon::PointingHand)
            } else {
                response
            }
        })
        .collect()
}
/// [`action_button`]'s plain neighbour: as tall and as rounded, in the
/// toolbar buttons' grey, for a second action beside a primary one.
pub(in crate::app) fn secondary_action_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let width = ui
        .painter()
        .layout_no_wrap(
            label.into(),
            egui::FontId::proportional(text::LABEL),
            Color32::WHITE,
        )
        .size()
        .x
        + 24.;
    let size = Vec2::new(width, TOOLBAR_SEGMENTS.height);
    toolbar_action_sized(ui, label, size, false, enabled, 0)
}
/// A primary button sized to its content, in the accent color: an optional
/// icon and the label centred together, with the segmented controls' height
/// and rounding.
pub(in crate::app) fn action_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let height = TOOLBAR_SEGMENTS.height;
    let (padding, icon_size, gap) = (12., 14., 6.);
    let text = ui.painter().layout_no_wrap(
        label.into(),
        egui::FontId::proportional(TOOLBAR_SEGMENTS.font),
        palette.tone(Tone::BRIGHT),
    );
    let content = text.size().x + icon.map_or(0., |_| icon_size + gap);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(content + 2. * padding, height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let (fill, stroke, ink) = if enabled {
        (
            if hovered && !pressed {
                palette.accent_hover()
            } else {
                palette.accent()
            },
            Color32::TRANSPARENT,
            palette.on_accent(),
        )
    } else {
        (
            palette.tone(Tone::CARD),
            palette.tone(Tone::RAISED),
            palette.tone(Tone::OUTLINE_STRONG),
        )
    };
    ui.painter().rect(
        rect,
        control_radius(height),
        fill,
        Stroke::new(1., stroke),
        egui::StrokeKind::Inside,
    );
    // Icon and label form one group centred in the button.
    let mut x = rect.center().x - content / 2.;
    if let Some(icon) = icon {
        icons::paint_at(
            ui.painter(),
            icon,
            Pos2::new(x + icon_size / 2., rect.center().y),
            icon_size,
            ink,
        );
        x += icon_size + gap;
    }
    let y = rect.center().y - text.size().y / 2.;
    ui.painter()
        .galley_with_override_text_color(Pos2::new(x, y), text, ink);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
/// Whether a [`segmented`] control of `labels` fits the space left, with
/// its segments and text at their tightest.
pub(in crate::app) fn segments_fit(ui: &egui::Ui, labels: &[&str]) -> bool {
    tightest_segments_width(ui, labels, &COMPACT_SEGMENTS) <= ui.available_width()
}
/// Compact segmented control for panels and filters: at least `width` wide
/// with roomy segments, but never wider than the space left in the panel;
/// there segments shrink to their labels, then the text a point, so labels
/// stay whole with at least 8 px padding.
pub(in crate::app) fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
    width: f32,
) -> bool {
    let labels: Vec<&str> = options.iter().map(|(_, label)| *label).collect();
    let preferred = segments_width(ui, &labels, &COMPACT_SEGMENTS);
    let tightest = tightest_segments_width(ui, &labels, &COMPACT_SEGMENTS);
    let width = width.max(preferred).min(ui.available_width().max(tightest));
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, COMPACT_SEGMENTS.height), Sense::hover());
    let selected = options.iter().position(|(option, _)| *option == *value);
    let responses = segment_track(ui, rect, response.id, &labels, selected, &COMPACT_SEGMENTS);
    for (response, (option, _)) in responses.iter().zip(options) {
        if response.clicked() && *value != *option {
            *value = *option;
            return true;
        }
    }
    false
}
/// The height of a panel drop-down, a little taller than a button.
pub(in crate::app) const DROPDOWN_HEIGHT: f32 = size::HEADER;
/// A drop-down in the panels' style: rounded, outlined, a chevron at its end.
/// It styles the rest of `ui`'s row too, so call it inside the row's closure,
/// or in [`keep_style`] when other widgets follow it in that row.
/// Every drop-down in the app is built here: `clippy.toml` disallows egui's
/// own [`egui::ComboBox`] constructors.
pub(in crate::app) fn dropdown(ui: &mut egui::Ui, id_salt: impl egui::AsIdSalt) -> egui::ComboBox {
    let palette = theme::palette(ui.ctx());
    let spacing = ui.spacing_mut();
    spacing.interact_size.y = DROPDOWN_HEIGHT;
    spacing.button_padding = Vec2::new(space::L, space::XS);
    spacing.icon_width = 14.;
    spacing.icon_spacing = space::S;
    let widgets = &mut ui.visuals_mut().widgets;
    for (visuals, fill, outline) in [
        (&mut widgets.inactive, Tone::FIELD, Tone::RAISED),
        (&mut widgets.hovered, Tone::RAISED, Tone::OUTLINE),
        (&mut widgets.active, Tone::HOVER, Tone::OUTLINE),
        (&mut widgets.open, Tone::RAISED, Tone::OUTLINE_STRONG),
    ] {
        visuals.corner_radius = (radius::CARD - 2.).into();
        visuals.weak_bg_fill = palette.tone(fill);
        visuals.bg_fill = palette.tone(fill);
        visuals.bg_stroke = Stroke::new(1., palette.tone(outline));
        visuals.expansion = 0.;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that builds an egui combo box, in the panels' style"
    )]
    let combo = egui::ComboBox::from_id_salt(id_salt).truncate();
    combo.icon(|ui, rect, visuals, _open| {
        icons::paint_at(
            ui.painter(),
            Icon::ChevronDown,
            rect.center(),
            14.,
            visuals.fg_stroke.color,
        );
    })
}
/// A [`dropdown`] `height` points tall, for a panel whose rows keep to a
/// smaller grid than drop-downs elsewhere (the Crop drawer, a tool drawer).
pub(in crate::app) fn dropdown_of_height(
    ui: &mut egui::Ui,
    id_salt: impl egui::AsIdSalt,
    height: f32,
) -> egui::ComboBox {
    let combo = dropdown(ui, id_salt);
    let spacing = ui.spacing_mut();
    spacing.interact_size.y = height;
    spacing.button_padding.y = space::XXS;
    combo
}
/// A row as tall as a [`dropdown`], laid out left to right, so the labels,
/// buttons and checkboxes before and after a drop-down sit on its middle.
/// Only the row's own widgets take the height.
pub(in crate::app) fn dropdown_row<R>(
    ui: &mut egui::Ui,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    keep_style(ui, |ui| {
        ui.spacing_mut().interact_size.y = DROPDOWN_HEIGHT;
        ui.horizontal(add).inner
    })
}
/// A one-line text field as tall as a [`dropdown`], its text on the middle,
/// for a field beside one.
pub(in crate::app) fn dropdown_text_edit(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .min_size(Vec2::new(0., DROPDOWN_HEIGHT))
        .vertical_align(egui::Align::Center)
        .margin(design::margin(space::M, space::XS))
}
/// Runs `add`, which draws a [`dropdown`], then puts back `ui`'s style, so
/// the widgets after it in the row keep their own look. Unlike
/// [`egui::Ui::scope`] it draws into `ui` itself, so the drop-down keeps the
/// id it would have had there.
pub(in crate::app) fn keep_style<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let style = ui.style().clone();
    let inner = add(ui);
    ui.set_style(style);
    inner
}
/// Sets a menu's width: `preferred`, or the width its widest
/// [`menu_item`] asked for, so that a long label never runs into its
/// shortcut (#979). Call it first in the menu, in place of
/// [`egui::Ui::set_width`].
pub(in crate::app) fn menu_width(ui: &mut egui::Ui, preferred: f32) {
    let needed = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(menu_width_id(ui)))
        .unwrap_or(0.);
    ui.set_width(preferred.max(needed));
}
/// Where [`menu_item`] records the width its menu needs. A menu is a popup
/// with its own layer, so the layer names it across frames.
fn menu_width_id(ui: &egui::Ui) -> egui::Id {
    egui::Id::new("menu-width").with(ui.layer_id())
}
/// The space between a menu row's label and its shortcut.
const MENU_SHORTCUT_GAP: f32 = space::XL;
/// A full-width menu row: optional check mark, label, right-aligned shortcut.
/// A row too narrow for both records the width it needs, for
/// [`menu_width`] to widen the menu, and discards the frame so it is drawn
/// again at that width before anyone sees the overlap.
pub(in crate::app) fn menu_item(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    enabled: bool,
    checked: bool,
) -> bool {
    let response = menu_row(ui, None, label, label, shortcut, enabled, checked);
    enabled && response.clicked()
}
/// A [`menu_item`] with `icon` between its check mark and its label, for
/// choices told apart at a glance by their shape, such as layouts. `name` is
/// what screen readers call it: the label in full where a
/// [`menu_heading`] above it shortens it ("Left and right" under "Split").
pub(in crate::app) fn menu_item_with_icon(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    name: &str,
    shortcut: &str,
    enabled: bool,
    checked: bool,
) -> bool {
    let paint = |painter: &egui::Painter, c: Pos2, color: Color32, _hovered: bool| {
        icons::paint_at(painter, icon, c, 15., color);
    };
    let response = menu_row(ui, Some(&paint), label, name, shortcut, enabled, checked);
    enabled && response.clicked()
}
/// A [`menu_item`] with a custom-painted icon in the icon column, returning
/// its response so callers can attach hover tips (such as why an item is
/// disabled).
pub(in crate::app) fn menu_item_with_custom_icon(
    ui: &mut egui::Ui,
    label: &str,
    name: &str,
    shortcut: &str,
    enabled: bool,
    checked: bool,
    paint_icon: impl Fn(&egui::Painter, Pos2, Color32, bool),
) -> egui::Response {
    menu_row(
        ui,
        Some(&paint_icon),
        label,
        name,
        shortcut,
        enabled,
        checked,
    )
}
/// A heading over the menu items after it, which it groups: in small
/// secondary text, lined up with their icons.
pub(in crate::app) fn menu_heading(ui: &mut egui::Ui, heading: &str) {
    let palette = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        heading.to_owned(),
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::SECONDARY),
    );
    let needed = (MENU_LABEL_INSET + galley.size().x + MENU_SHORTCUT_INSET).ceil();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), Sense::hover());
    fit_menu_row(ui, rect, needed);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, heading));
    // Nearer the items it heads than the row above it.
    let y = rect.bottom() - 2. - galley.size().y;
    ui.painter().galley(
        Pos2::new(rect.left() + MENU_LABEL_INSET, y),
        galley,
        Color32::PLACEHOLDER,
    );
}
#[allow(clippy::type_complexity)]
fn menu_row(
    ui: &mut egui::Ui,
    paint_icon: Option<&dyn Fn(&egui::Painter, Pos2, Color32, bool)>,
    label: &str,
    name: &str,
    shortcut: &str,
    enabled: bool,
    checked: bool,
) -> egui::Response {
    let inset = MENU_LABEL_INSET
        + if paint_icon.is_some() {
            MENU_ICON_ROOM
        } else {
            0.
        };
    let palette = theme::palette(ui.ctx());
    let label_galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(text::BODY),
        Color32::PLACEHOLDER,
    );
    let shortcut_galley = (!shortcut.is_empty()).then(|| {
        ui.painter().layout_no_wrap(
            shortcut.to_owned(),
            egui::FontId::proportional(text::SMALL),
            palette.tone(if enabled {
                Tone::MUTED
            } else {
                Tone::OUTLINE_STRONG
            }),
        )
    });
    let needed = (inset
        + label_galley.size().x
        + shortcut_galley
            .as_ref()
            .map_or(0., |g| MENU_SHORTCUT_GAP + g.size().x)
        + MENU_SHORTCUT_INSET)
        .ceil();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 24.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    fit_menu_row(ui, rect, needed);
    response.widget_info(|| {
        if checked {
            egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, true, name)
        } else {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name)
        }
    });
    let hot = enabled && (response.hovered() || response.has_focus());
    if hot {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.accent());
    }
    let color = if hot {
        palette.on_accent_text(Tone::BRIGHT)
    } else {
        palette.tone(if enabled { Tone::TEXT } else { Tone::DISABLED })
    };
    if checked {
        let c = rect.left_center() + Vec2::new(11., 0.);
        icons::paint_at(ui.painter(), Icon::Check, c, 13., color);
    }
    if let Some(paint_icon) = paint_icon {
        let c = rect.left_center() + Vec2::new(MENU_LABEL_INSET + MENU_ICON_ROOM / 2. - 4., 0.);
        paint_icon(ui.painter(), c, color, hot);
    }
    let y = rect.center().y - label_galley.size().y / 2.;
    ui.painter().galley_with_override_text_color(
        Pos2::new(rect.left() + inset, y),
        label_galley,
        color,
    );
    if let Some(galley) = shortcut_galley {
        let at = Pos2::new(
            rect.right() - MENU_SHORTCUT_INSET - galley.size().x,
            rect.center().y - galley.size().y / 2.,
        );
        ui.painter().galley(at, galley, Color32::PLACEHOLDER);
    }
    response
}
/// A menu row's label from the row's left edge, past the check mark.
const MENU_LABEL_INSET: f32 = 22.;
/// The room an icon takes before a [`menu_item_with_icon`]'s label.
const MENU_ICON_ROOM: f32 = 26.;
/// A menu row's shortcut from the row's right edge.
const MENU_SHORTCUT_INSET: f32 = 10.;
/// A quiet line under a menu's rows, lined up with their labels: why the
/// rows above it are disabled, say, which a disabled row can't show on hover.
pub(in crate::app) fn menu_note(ui: &mut egui::Ui, note: &str) {
    let palette = theme::palette(ui.ctx());
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: MENU_LABEL_INSET as i8,
            right: MENU_SHORTCUT_INSET as i8,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(note)
                        .size(text::SMALL)
                        .color(palette.tone(Tone::MUTED)),
                )
                .wrap(),
            );
        });
}
pub(in crate::app) fn menu_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1., theme::palette(ui.ctx()).tone(Tone::OUTLINE)),
    );
}
/// True for a context-menu click: a right click, or Control-click on macOS.
pub(in crate::app) fn context_clicked(response: &egui::Response) -> bool {
    response.secondary_clicked()
        || (cfg!(target_os = "macos")
            && response.clicked()
            && response.ctx.input(|i| i.modifiers.ctrl))
}
/// Like `Response::context_menu`, but Control-click also opens it on macOS.
pub(in crate::app) fn context_menu(response: &egui::Response, add: impl FnOnce(&mut egui::Ui)) {
    menu_at_pointer(response, context_clicked(response), add);
}
/// A menu at the pointer over `response`, opened when `open` and closed by any
/// other click on it: [`context_menu`]'s, for a widget where some context
/// clicks do something else.
pub(in crate::app) fn menu_at_pointer(
    response: &egui::Response,
    open: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    let command = if open {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() || context_clicked(response) {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::menu(response)
        .open_memory(command)
        .at_pointer_fixed()
        .show(add);
}
/// Widens the menu for a row of `rect` that needs `needed`, as [`menu_item`]
/// describes.
fn fit_menu_row(ui: &mut egui::Ui, rect: Rect, needed: f32) {
    if needed > rect.width().ceil() {
        // Counting the width in the menu's bounds lets egui place the
        // popup for it already on the frame it opens, before the redraw.
        ui.expand_to_include_x(rect.left() + needed);
        let id = menu_width_id(ui);
        let recorded = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(0.);
        if needed > recorded {
            ui.ctx().data_mut(|d| d.insert_temp(id, needed));
            ui.ctx()
                .request_discard("a menu row is wider than its menu");
        }
    }
}
/// A menu row that opens `add` as a submenu, drawn as [`menu_item`] draws its
/// rows: the label where theirs start, a chevron where their shortcuts end,
/// highlighted while hovered, focused or open.
pub(in crate::app) fn submenu<R>(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    const CHEVRON: f32 = 12.;
    let palette = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(text::BODY),
        Color32::PLACEHOLDER,
    );
    let needed =
        (MENU_LABEL_INSET + galley.size().x + MENU_SHORTCUT_GAP + CHEVRON + MENU_SHORTCUT_INSET)
            .ceil();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 24.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    fit_menu_row(ui, rect, needed);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let inner = enabled
        .then(|| egui::containers::menu::SubMenu::new().show(ui, &response, add))
        .flatten();
    let lit = enabled && (response.hovered() || response.has_focus() || inner.is_some());
    if lit {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.accent());
    }
    let color = if lit {
        palette.on_accent_text(Tone::BRIGHT)
    } else {
        palette.tone(if enabled { Tone::TEXT } else { Tone::DISABLED })
    };
    let y = rect.center().y - galley.size().y / 2.;
    ui.painter().galley_with_override_text_color(
        Pos2::new(rect.left() + MENU_LABEL_INSET, y),
        galley,
        color,
    );
    let chevron = Pos2::new(
        rect.right() - MENU_SHORTCUT_INSET - CHEVRON / 2.,
        rect.center().y,
    );
    icons::paint_at(ui.painter(), Icon::ChevronRight, chevron, CHEVRON, color);
    inner.map(|r| r.inner)
}
/// The frame of a modal window such as Preferences or Export.
pub(in crate::app) fn modal_frame(palette: &theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.tone(Tone::CARD))
        .stroke(Stroke::new(1., palette.tone(Tone::OUTLINE)))
        .corner_radius(radius::DIALOG)
}
/// `response`'s control, called `name` for screen readers: the label shown
/// beside it, or for an icon its hover text. egui names a text field, a
/// number or a drop-down only by a label it draws itself, which the panels'
/// controls don't use.
pub(in crate::app) fn named(response: egui::Response, name: &str) -> egui::Response {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}
/// A drop-down's [`egui::ComboBox::show_ui`] result, its button called `name`
/// for screen readers, as [`named`] calls other controls.
pub(in crate::app) fn named_menu<R>(
    menu: egui::InnerResponse<R>,
    name: &str,
) -> egui::InnerResponse<R> {
    let egui::InnerResponse { inner, response } = menu;
    egui::InnerResponse::new(inner, named(response, name))
}
/// Makes the [`egui::Modal`] whose contents `ui` draws a modal dialog called
/// `title` for screen readers. egui gives a modal's area no role or name; its
/// contents sit under the node of the area's move response, which egui keys
/// on the area's layer as `"move"`, so that node is the dialog's.
pub(in crate::app) fn name_dialog(ui: &egui::Ui, title: &str) {
    ui.ctx()
        .accesskit_node_builder(ui.layer_id().id.with("move"), |node| {
            node.set_role(egui::accesskit::Role::Dialog);
            node.set_label(title);
            node.set_modal();
        });
}
/// The button that confirms a modal window ("Done", "Export").
pub(in crate::app) fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    ui.add(
        egui::Button::new(egui::RichText::new(text).color(palette.on_accent()))
            .fill(palette.accent())
            // As tall as the plain buttons beside it, which the row's padding sizes.
            .min_size(Vec2::new(84., 0.)),
    )
}
/// A modal window asking before an action: a title, a line of detail and
/// `buttons`, the last one primary. Returns the choice clicked, `dismissed`
/// when the window is closed, or None while it is open. Return confirms
/// nothing unless a button has focus. A `truncated` detail stays on one line,
/// e.g. a path. Longer details scroll independently of the title and buttons.
pub(in crate::app) fn confirm_modal<T: Copy>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    detail: &str,
    truncated: bool,
    buttons: &[(&str, T)],
    dismissed: T,
) -> Option<T> {
    let palette = theme::palette(ctx);
    let mut choice = None;
    let response = egui::Modal::new(egui::Id::new(id))
        .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
        .show(ctx, |ui| {
            name_dialog(ui, title);
            ui.set_width(420.);
            ui.label(
                egui::RichText::new(title)
                    .size(text::TITLE)
                    .color(palette.tone(Tone::STRONG)),
            );
            ui.add_space(space::S);
            let detail = egui::Label::new(
                egui::RichText::new(detail)
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SECONDARY)),
            );
            if truncated {
                ui.add(detail.truncate());
            } else {
                // Reserve room for the frame, heading and actions even on a
                // short viewport. In particular, Synchronize Folder can list
                // hundreds of missing photos here.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 180.).clamp(0., 360.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(detail.wrap());
                    });
            }
            ui.add_space(space::XXL);
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = button::DIALOG;
                for (i, (text, value)) in buttons.iter().enumerate() {
                    let clicked = if i + 1 == buttons.len() {
                        primary_button(ui, text).clicked()
                    } else {
                        ui.button(*text).clicked()
                    };
                    if clicked {
                        choice = Some(*value);
                    }
                }
            });
        });
    choice.or(response.should_close().then_some(dismissed))
}
/// A confirmation for something that can't be undone with Undo, such as
/// removing photos from the catalog: Cancel has the focus, so Return or
/// Space alone cancels, as do Escape and a click outside; the action needs a
/// click, or Tab to it first. Keys already held down when it opened (a held
/// Delete repeating, a Return still down) do nothing until they are
/// released. Several actions may follow Cancel, the last the primary one:
/// Some(Some(i)) for `actions[i]`, Some(None) for cancelling, None while it
/// is open. Tab goes from Cancel to each in turn.
pub(in crate::app) fn destructive_choice(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    lines: &[String],
    cancel: &str,
    actions: &[&str],
) -> Option<Option<usize>> {
    destructive_choice_warned(ctx, id, title, None, lines, cancel, actions)
}

/// [`destructive_choice`], with `warning` below the title in the danger
/// color, for what can't be undone.
pub(in crate::app) fn destructive_choice_warned(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    warning: Option<&str>,
    lines: &[String],
    cancel: &str,
    actions: &[&str],
) -> Option<Option<usize>> {
    destructive_choice_with(ctx, id, title, warning, lines, &mut |_| {}, cancel, actions)
}

/// [`destructive_choice_warned`], with `choices` drawn below its lines and
/// above its buttons: options the action is taken with. They come before
/// Cancel, so Tab from Cancel still goes to the actions.
#[allow(clippy::too_many_arguments, reason = "one dialog's parts")]
pub(in crate::app) fn destructive_choice_with(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    warning: Option<&str>,
    lines: &[String],
    choices: &mut dyn FnMut(&mut egui::Ui),
    cancel: &str,
    actions: &[&str],
) -> Option<Option<usize>> {
    /// The keys down when the dialog first showed, until all are released.
    #[derive(Clone, Default)]
    struct Opened {
        held: Vec<egui::Key>,
        focused: bool,
    }
    let key = egui::Id::new(id).with("destructive-confirm");
    let down: Vec<egui::Key> = ctx.input(|i| i.keys_down.iter().copied().collect());
    let mut opened = ctx
        .data_mut(|d| d.get_temp::<Opened>(key))
        .unwrap_or_else(|| Opened {
            held: down.clone(),
            focused: false,
        });
    // While a key held from before is down, no key reaches the buttons.
    opened.held.retain(|k| down.contains(k));
    if !opened.held.is_empty() {
        ctx.input_mut(|i| {
            i.events.retain(|e| !matches!(e, egui::Event::Key { .. }));
        });
    }
    let palette = theme::palette(ctx);
    let mut choice = None;
    let response = egui::Modal::new(egui::Id::new(id))
        .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
        .show(ctx, |ui| {
            name_dialog(ui, title);
            ui.set_width(440.);
            ui.label(
                egui::RichText::new(title)
                    .size(text::TITLE)
                    .color(palette.tone(Tone::STRONG)),
            );
            ui.add_space(space::S);
            if let Some(warning) = warning {
                ui.label(
                    egui::RichText::new(warning)
                        .size(text::LABEL)
                        .strong()
                        .color(palette.danger()),
                );
                ui.add_space(space::S);
            }
            for line in lines {
                ui.label(
                    egui::RichText::new(line)
                        .size(text::LABEL)
                        .color(palette.tone(Tone::SECONDARY)),
                );
            }
            choices(ui);
            ui.add_space(space::XXL);
            // Ids of their own, so the focus stays on Cancel when the
            // choices above them change.
            let row = egui::UiBuilder::new().id(egui::Id::new(id).with("actions"));
            ui.scope_builder(row, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    let cancelled = ui.button(cancel);
                    // Cancel has the focus at first, and keeps it while a key
                    // held from before is down (egui moves focus on Tab before
                    // anything here sees the key).
                    if !opened.focused || !opened.held.is_empty() {
                        cancelled.request_focus();
                        opened.focused = true;
                    }
                    if cancelled.clicked() {
                        choice = Some(None);
                    }
                    for (i, action) in actions.iter().enumerate() {
                        let clicked = if i + 1 == actions.len() {
                            primary_button(ui, action).clicked()
                        } else {
                            ui.button(*action).clicked()
                        };
                        if clicked {
                            choice = Some(Some(i));
                        }
                    }
                })
            });
        });
    let choice = choice.or(response.should_close().then_some(None));
    ctx.data_mut(|d| match choice {
        Some(_) => d.remove::<Opened>(key),
        None => {
            d.insert_temp(key, opened);
        }
    });
    choice
}
/// "1 photo", "2 photos": `n` with the word for its number.
pub(in crate::app) use crate::app::formatting::plural;
/// A form row as in Lightroom's dialogs: a right-aligned label in a fixed
/// column, then the controls.
pub(in crate::app) fn form_row(
    ui: &mut egui::Ui,
    label: &str,
    contents: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(150., 28.), Sense::hover());
        ui.painter().text(
            rect.right_center() - Vec2::new(12., 0.),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::proportional(text::BODY),
            theme::palette(ui.ctx()).tone(Tone::SECONDARY),
        );
        contents(ui);
    });
}
/// A row in a tool drawer, as its sliders are: the label right-aligned,
/// ending [`LABEL_GAP`] short of the label column, and `add`'s control
/// starting as far past it. With `top`, the label sits beside a tall
/// control's first line (a [`text_box`]) instead of its middle.
pub(in crate::app) fn drawer_row(
    ui: &mut egui::Ui,
    label: &str,
    top: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    let row = |ui: &mut egui::Ui| {
        let spacing = ui.spacing().item_spacing.x;
        // A text box's first line, with its margin above and below.
        let height = if top {
            size::CONTROL + space::M
        } else {
            size::CONTROL
        };
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(label_column(ui) - LABEL_GAP, height),
            Sense::hover(),
        );
        ui.painter().text(
            rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::proportional(text::SMALL),
            theme::palette(ui.ctx()).tone(Tone::SOFT),
        );
        // Only the gap after the label widens: the control keeps its own
        // spacing.
        ui.add_space((LABEL_GAP + LABEL_GAP - spacing).max(0.));
        add(ui);
    };
    // A row as tall as its control, not the room left below it.
    if top {
        ui.horizontal_top(row);
    } else {
        ui.horizontal(row);
    }
}
/// A tool drawer's line of help under a control, starting where the
/// control does.
pub(in crate::app) fn drawer_help(ui: &mut egui::Ui, help: &str) {
    ui.horizontal(|ui| {
        ui.add_space(control_left(ui));
        ui.add(
            egui::Label::new(
                egui::RichText::new(help)
                    .size(text::MICRO)
                    .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
            )
            .wrap(),
        );
    });
}
/// A drawer's note of its own, as wide as the drawer: under its tabs, or a
/// panel's Help without a label. [`drawer_help`] is a control's, in the
/// controls' column.
pub(in crate::app) fn drawer_note(ui: &mut egui::Ui, note: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(note)
                .size(text::MICRO)
                .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
        )
        .wrap(),
    );
}
/// A path for display, with the home folder as `~`.
pub(in crate::app) fn pretty_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && text.starts_with(&home) => {
            format!("~{}", &text[home.len()..])
        }
        _ => text,
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;

    fn frame(
        ctx: &egui::Context,
        size: Vec2,
        detail: &str,
        events: Vec<egui::Event>,
    ) -> (Option<bool>, egui::accesskit::TreeUpdate) {
        let mut choice = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                choice = confirm_modal(
                    ui.ctx(),
                    "folder-sync-remove",
                    "Remove missing photos?",
                    detail,
                    false,
                    &[("Cancel", false), ("Remove", true)],
                    false,
                );
            },
        );
        output.textures_delta.clear();
        (choice, output.platform_output.accesskit_update.unwrap())
    }

    #[test]
    fn long_removal_confirmation_keeps_title_and_buttons_in_view() {
        for size in [Vec2::new(1280., 720.), Vec2::new(640., 360.)] {
            for count in [1, 30, 100] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let detail = format!(
                    "These photos are removed from the catalog with what they hold:\n{}",
                    (0..count)
                        .map(|i| format!("IMG_{i:04}.NEF: Edited, Keywords, 2 virtual copies"))
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                // Let the centered modal settle after its first sizing pass.
                for _ in 0..3 {
                    assert_eq!(frame(&ctx, size, &detail, vec![]).0, None);
                }
                let (_, tree) = frame(&ctx, size, &detail, vec![]);
                for label in ["Remove missing photos?", "Cancel", "Remove"] {
                    let node = tree
                        .nodes
                        .iter()
                        .map(|(_, node)| node)
                        // The text and buttons, not the dialog named after the title.
                        .filter(|node| node.role() != egui::accesskit::Role::Dialog)
                        .find(|node| node.label() == Some(label) || node.value() == Some(label))
                        .unwrap_or_else(|| panic!("missing {label}"));
                    let b = node.bounds().expect("placed");
                    assert!(
                        b.x0 >= 0. && b.y0 >= 0. && b.x1 <= size.x as f64 && b.y1 <= size.y as f64,
                        "{label} outside {size:?} with {count} photos: {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn long_confirmation_scrolls_to_the_last_photo_and_buttons_still_work() {
        let size = Vec2::new(640., 360.);
        let detail = (0..100)
            .map(|i| format!("IMG_{i:04}.NEF: Edited, Keywords"))
            .collect::<Vec<_>>()
            .join("\n");
        for (button, expected) in [("Cancel", false), ("Remove", true)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            for _ in 0..4 {
                assert_eq!(frame(&ctx, size, &detail, vec![]).0, None);
            }
            frame(
                &ctx,
                size,
                &detail,
                vec![egui::Event::PointerMoved(Pos2::new(320., 180.))],
            );
            let events = vec![
                egui::Event::PointerMoved(Pos2::new(320., 180.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0., -10_000.),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            assert_eq!(frame(&ctx, size, &detail, events).0, None);
            for _ in 0..30 {
                assert_eq!(frame(&ctx, size, &detail, vec![]).0, None);
            }
            let (_, tree) = frame(&ctx, size, &detail, vec![]);
            let last = tree
                .nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.value() == Some("IMG_0099.NEF: Edited, Keywords"))
                .expect("last photo")
                .bounds()
                .expect("placed");
            let action = tree
                .nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.label() == Some(button))
                .expect("action")
                .bounds()
                .expect("placed");
            assert!(last.y0 > 0. && last.y1 < action.y0, "{last:?}");
            let pos = Pos2::new(
                ((action.x0 + action.x1) / 2.) as f32,
                ((action.y0 + action.y1) / 2.) as f32,
            );
            for pressed in [true, false] {
                let choice = frame(
                    &ctx,
                    size,
                    &detail,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                )
                .0;
                assert_eq!(choice, if pressed { None } else { Some(expected) });
            }
        }
    }
}

#[cfg(test)]
mod slider_tests {
    use super::*;

    #[test]
    fn a_slider_from_zero_fills_from_its_left_end_with_no_centre_mark() {
        // Feather, 0–100 with 50 as its default: not a centred slider.
        assert_eq!(
            fill_origin(0., 0.5, false),
            FillOrigin {
                value: 0.,
                tick: Tick::Hidden
            }
        );
        // Exposure, centred on 0.
        assert_eq!(
            fill_origin(-5., 0., false),
            FillOrigin {
                value: 0.,
                tick: Tick::Shown
            }
        );
        // Scale, 50–150% around a neutral 100%, keeps its mark.
        assert_eq!(
            fill_origin(0.5, 1., false),
            FillOrigin {
                value: 1.,
                tick: Tick::Shown
            }
        );
        // Temp keeps its As Shot mark.
        assert_eq!(
            fill_origin(2000., 5500., true),
            FillOrigin {
                value: 5500.,
                tick: Tick::Shown
            }
        );
        // Color Sat, 0–100 with 0 as its default: colored rail, no left-edge mark.
        assert_eq!(
            fill_origin(0., 0., true),
            FillOrigin {
                value: 0.,
                tick: Tick::Hidden
            }
        );
    }

    /// Frames of Exposure's slider in a 400 × 40 panel: a click on its number
    /// field, then `typed` and Return. Returns the value after.
    fn type_into_exposure(start: f32, typed: &str) -> f32 {
        let ctx = egui::Context::default();
        let mut value = start;
        let field = Pos2::new(400. - SLIDER_VALUE_WIDTH / 2., 12.);
        let frames = [
            vec![egui::Event::PointerMoved(field)],
            vec![egui::Event::PointerButton {
                pos: field,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerButton {
                pos: field,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            vec![egui::Event::Text(typed.into())],
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            vec![],
        ];
        for events in frames {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 40.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            setting_slider(
                                ui,
                                &mut StepName::default(),
                                ParameterId::Exposure,
                                &mut value,
                                0.,
                            );
                        });
                },
            );
            output.textures_delta.clear();
        }
        value
    }

    #[test]
    fn typed_values_take_the_settings_valid_range_beyond_the_rail() {
        // Exposure's rail spans ±5 EV; a recipe may hold ±8.
        assert_eq!(type_into_exposure(0., "6"), 6.);
        assert_eq!(type_into_exposure(0., "-7.5"), -7.5);
        assert_eq!(type_into_exposure(0., "9"), 8.);
        assert_eq!(type_into_exposure(0., "1.25"), 1.25);
    }

    #[test]
    fn typed_nan_changes_nothing() {
        // NaN parses as a number, which egui's limits would make a range end.
        for typed in ["nan", "NaN", "+nan", "-nan", "inf"] {
            let expected = if typed == "inf" { 8. } else { 1.5 };
            assert_eq!(type_into_exposure(1.5, typed), expected, "{typed}");
        }
    }

    /// Exposure's number field dragged by `dx` points from `start`.
    fn drag_exposure(start: f32, dx: f32) -> f32 {
        let ctx = egui::Context::default();
        let mut value = start;
        let field = Pos2::new(400. - SLIDER_VALUE_WIDTH / 2., 12.);
        let to = field + Vec2::new(dx, 0.);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut frames = vec![
            vec![egui::Event::PointerMoved(field)],
            vec![button(field, true)],
        ];
        for step in 1..=10 {
            frames.push(vec![egui::Event::PointerMoved(
                field + (to - field) * step as f32 / 10.,
            )]);
        }
        frames.push(vec![button(to, false)]);
        for events in frames {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 40.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            setting_slider(
                                ui,
                                &mut StepName::default(),
                                ParameterId::Exposure,
                                &mut value,
                                0.,
                            );
                        });
                },
            );
            output.textures_delta.clear();
        }
        value
    }

    #[test]
    fn dragging_the_number_stays_on_the_rail_and_never_pushes_further_out() {
        assert_eq!(drag_exposure(0., 3000.), 5.);
        assert_eq!(drag_exposure(0., -3000.), -5.);
        // An imported 6.5 EV: dragging further out leaves it; back in moves it.
        assert_eq!(drag_exposure(6.5, 300.), 6.5);
        let back = drag_exposure(6.5, -30.);
        assert!(back < 6.5 && back > 5., "{back}");
    }

    #[test]
    fn stepping_the_number_is_relative_input_typing_is_not() {
        let (rail, typed) = (-5. ..=5., (-8., 8.));
        let relative = |before, entered| {
            number_input(NumberInput::Relative, before, entered, rail.clone(), typed)
        };
        // An arrow key at the rail's end, or on an imported value beyond it, never
        // pushes further out; stepping back in moves it.
        assert_eq!(relative(5., 5.1), 5.);
        assert_eq!(relative(6.5, 6.6), 6.5);
        assert_eq!(relative(6.5, 6.4), 6.4);
        assert_eq!(
            number_input(NumberInput::Typed, 0., 6., rail.clone(), typed),
            6.
        );
        assert_eq!(number_input(NumberInput::Typed, 0., 9., rail, typed), 8.);
    }

    /// Exposure's slider from `start`, with `tabs` Tab presses to move the focus,
    /// then Up pressed `ups` times.
    fn step_exposure(start: f32, tabs: usize, ups: usize) -> f32 {
        let ctx = egui::Context::default();
        let mut value = start;
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let mut frames = vec![vec![]];
        frames.extend((0..tabs).map(|_| vec![key(egui::Key::Tab)]));
        frames.extend((0..ups).map(|_| vec![key(egui::Key::ArrowUp)]));
        frames.push(vec![]);
        for events in frames {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 40.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            setting_slider(
                                ui,
                                &mut StepName::default(),
                                ParameterId::Exposure,
                                &mut value,
                                0.,
                            );
                        });
                },
            );
            output.textures_delta.clear();
        }
        value
    }

    /// Exposure's slider from `start`, stepped up `steps` times by a screen reader's
    /// Increment action on its number.
    fn increment_exposure_assistively(start: f32, steps: usize) -> f32 {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut value = start;
        let input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 40.))),
            events,
            ..Default::default()
        };
        let mut run = |events| {
            let mut output = ctx.run_ui(input(events), |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        setting_slider(
                            ui,
                            &mut StepName::default(),
                            ParameterId::Exposure,
                            &mut value,
                            0.,
                        );
                    });
            });
            output.textures_delta.clear();
            output.platform_output.accesskit_update
        };
        let update = run(vec![]).expect("accessibility is on");
        let (number, _) = update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::SpinButton)
            .expect("the number is a spin button");
        let number = *number;
        for _ in 0..steps {
            run(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Increment,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: number,
                    data: None,
                },
            )]);
        }
        run(vec![]);
        value
    }

    #[test]
    fn a_screen_reader_steps_the_number_within_the_rail() {
        assert!(increment_exposure_assistively(0., 1) > 0.);
        assert_eq!(increment_exposure_assistively(5., 3), 5.);
        assert_eq!(increment_exposure_assistively(6.5, 3), 6.5);
    }

    #[test]
    fn arrow_keys_on_the_focused_number_step_it_within_the_rail() {
        // Find the Tab press that focuses the number: Up then moves 0 up.
        let tabs = (1..6)
            .find(|&tabs| step_exposure(0., tabs, 1) > 0.)
            .expect("Tab reaches the number field");
        assert_eq!(step_exposure(5., tabs, 3), 5.);
        assert_eq!(step_exposure(6.5, tabs, 3), 6.5);
    }
}

#[cfg(test)]
mod segment_tests {
    use super::*;

    #[test]
    fn segments_narrow_their_padding_rather_than_outgrow_their_place() {
        // The Navigator's zoom levels in a narrow panel once grew past it,
        // where the panel was no longer painted.
        let options = [
            (0, "Fit"),
            (1, "50%"),
            (2, "100%"),
            (3, "200%"),
            (4, "400%"),
        ];
        let ctx = egui::Context::default();
        let mut drawn = None;
        let mut place = 0.;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
            let at_min_padding = label_widths(ui, &labels, COMPACT_SEGMENTS.font - 1.)
                .iter()
                .map(|w| w + 2. * SEGMENT_MIN_PADDING)
                .sum::<f32>()
                + 2. * SEGMENT_INSET;
            // Narrower than the minimum padding allows, wider than the tightest.
            place = at_min_padding - 10.;
            assert!(place >= tightest_segments_width(ui, &labels, &COMPACT_SEGMENTS));
            ui.allocate_ui(Vec2::new(place, 40.), |ui| {
                ui.set_max_width(place);
                let mut value = 0;
                let before = ui.cursor().left();
                segmented(ui, &mut value, &options, place);
                drawn = Some(ui.min_rect().right() - before);
            });
        });
        output.textures_delta.clear();
        let drawn = drawn.expect("drawn");
        assert!(drawn <= place + 0.5, "{drawn} wide in {place}");
    }
}

/// A spinner `size` points across with a hairline stroke: egui's draws three
/// points thick at any size, heavy beside the interface's text.
pub(in crate::app) fn spinner(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_spinner(ui, rect, None);
    response
}
/// [`spinner`] painted into `rect`, in `color` or the interface's grey.
pub(in crate::app) fn paint_spinner(ui: &egui::Ui, rect: Rect, color: Option<Color32>) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    // egui subtracts its predicted frame time (~16.7 ms at 60 Hz) from
    // `request_repaint_after`, so 50 ms lands near ~30 fps on 60 Hz displays
    // instead of repainting every frame while background work runs.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(50));
    let radius = rect.width().min(rect.height()) / 2. - 1.;
    let time = ui.input(|i| i.time);
    // egui's sweep: a turn a second, the arc growing and shrinking.
    let start = time * std::f64::consts::TAU;
    let end = start + 240f64.to_radians() * time.sin();
    let points: Vec<Pos2> = (0..=24)
        .map(|k| {
            let angle = start + (end - start) * k as f64 / 24.;
            let (sin, cos) = angle.sin_cos();
            rect.center() + radius * Vec2::new(cos as f32, sin as f32)
        })
        .collect();
    let color = color.unwrap_or_else(|| theme::palette(ui.ctx()).tone(Tone::LABEL));
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.5, color)));
}

/// The slider grid's label column: captions end 5 pt short of it, slider
/// rails and controls start 5 pt past it.
const LABEL_COLUMN: f32 = 68.;
fn label_column_id() -> egui::Id {
    egui::Id::new("rawmakase-label-column")
}
/// The label column's width where `ui` draws: [`LABEL_COLUMN`], or a
/// narrower one a [`LabelColumn`] set.
pub(in crate::app) fn label_column(ui: &egui::Ui) -> f32 {
    ui.ctx()
        .data(|d| d.get_temp::<f32>(label_column_id()))
        .unwrap_or(LABEL_COLUMN)
}
/// Between the label column and what is beside it: captions end this far
/// short of it, slider rails and controls start this far past it.
pub(in crate::app) const LABEL_GAP: f32 = 5.;
/// How wide egui lays out a button reading `label` in `ui`: its text in the
/// Button style between its side padding. A [small](egui::Button::small)
/// button trims only its top and bottom padding, so it is as wide.
pub(in crate::app) fn button_width(ui: &egui::Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            label.to_owned(),
            egui::TextStyle::Button.resolve(ui.style()),
            Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 2. * ui.spacing().button_padding.x
}
/// Where a row's slider rail or control starts, from the row's left.
pub(in crate::app) fn control_left(ui: &egui::Ui) -> f32 {
    label_column(ui) + LABEL_GAP
}
/// While alive, the slider grid's label column is `width` wide: Develop's
/// tool drawers, whose labels are short, give the controls the room.
pub(in crate::app) struct LabelColumn {
    ctx: egui::Context,
    before: Option<f32>,
}
impl LabelColumn {
    pub(in crate::app) fn enter(ui: &egui::Ui, width: f32) -> Self {
        let ctx = ui.ctx().clone();
        let before = ctx.data_mut(|d| {
            let before = d.get_temp::<f32>(label_column_id());
            d.insert_temp(label_column_id(), width);
            before
        });
        Self { ctx, before }
    }
}
impl Drop for LabelColumn {
    fn drop(&mut self) {
        self.ctx.data_mut(|d| match self.before {
            Some(width) => {
                d.insert_temp(label_column_id(), width);
            }
            None => d.remove::<f32>(label_column_id()),
        });
    }
}

/// Two columns of dots marking a surface that can be dragged.
pub(in crate::app) fn paint_drag_grip(painter: &egui::Painter, center: Pos2, ink: Color32) {
    for x in [-2., 2.] {
        for y in [-4., 0., 4.] {
            painter.circle_filled(center + Vec2::new(x, y), 1.2, ink);
        }
    }
}

/// The caption band at the top of Develop's tab panel, naming what it shows
/// as the panels' section headers do. Returns the band, for what its right
/// end holds.
pub(in crate::app) fn panel_caption(ui: &mut egui::Ui, name: &str) -> Rect {
    ui.add_space(inset::SECTION);
    caption_band(ui, name, false)
}

/// As [`panel_caption`], with a visible grip for a movable panel.
pub(in crate::app) fn panel_caption_with_grip(ui: &mut egui::Ui, name: &str) -> Rect {
    caption_band(ui, name, true)
}

fn caption_band(ui: &mut egui::Ui, name: &str, grip: bool) -> Rect {
    let palette = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), size::HEADER),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, radius::CONTROL, palette.tone(Tone::CARD));
    let mut text_x = rect.left() + space::M;
    if grip {
        paint_drag_grip(
            ui.painter(),
            Pos2::new(rect.left() + space::L, rect.center().y),
            palette.tone(Tone::SECONDARY),
        );
        text_x += space::XL;
    }
    ui.painter().text(
        Pos2::new(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name.to_uppercase(),
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::MUTED),
    );
    rect
}
/// How far a [`text_box`]'s text starts inside it.
pub(in crate::app) const TEXT_BOX_INSET: f32 = space::M;
/// A text box: a rounded, outlined box `rows` lines tall that wraps what is
/// typed, as [`search_field`]'s box looks, lit while it has the keyboard.
/// `hint` shows while it is empty; at most `limit` characters. Returns the
/// text field's response.
pub(in crate::app) fn text_box(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    rows: usize,
    limit: usize,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    // The box goes under the text, its look known once the field is drawn.
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::new()
        .inner_margin(crate::app::ui::design::margin(TEXT_BOX_INSET, space::S))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text(hint)
                    .frame(egui::Frame::new())
                    .font(egui::FontId::proportional(text::LABEL))
                    .desired_rows(rows)
                    .char_limit(limit)
                    .desired_width(ui.available_width()),
            )
        });
    let response = inner.inner;
    let focused = response.has_focus();
    ui.painter().set(
        backdrop,
        egui::epaint::RectShape::new(
            inner.response.rect,
            6.,
            palette.tone(if focused { Tone::BAR } else { Tone::CARD }),
            Stroke::new(
                1.,
                if focused {
                    palette.accent()
                } else {
                    palette.tone(Tone::RAISED)
                },
            ),
            egui::StrokeKind::Inside,
        ),
    );
    response
}
/// A search field: a rounded box with a magnifier, the text and a button that
/// clears it. Returns the text field's response.
pub(in crate::app) fn search_field(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    search_field_with_id(ui, text, hint, None)
}
/// A [`search_field`] whose text field has id `id`, for code that asks egui
/// about its focus before it is drawn.
pub(in crate::app) fn search_field_with_id(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    id: Option<egui::Id>,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), Sense::hover());
    let field = rect
        .with_min_x(rect.left() + 28.)
        .with_max_x(rect.right() - 26.);
    // The box goes under the text, its look known once the field is drawn.
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(field)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                let field = egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .frame(egui::Frame::new())
                    .font(egui::FontId::proportional(text::LABEL))
                    .desired_width(field.width());
                named(
                    ui.add(match id {
                        Some(id) => field.id(id),
                        None => field,
                    }),
                    hint,
                )
            },
        )
        .inner;
    let focused = response.has_focus();
    ui.painter().set(
        backdrop,
        egui::epaint::RectShape::new(
            rect,
            6.,
            palette.tone(if focused { Tone::BAR } else { Tone::CARD }),
            Stroke::new(
                1.,
                if focused {
                    palette.accent()
                } else {
                    palette.tone(Tone::RAISED)
                },
            ),
            egui::StrokeKind::Inside,
        ),
    );
    icons::paint_at(
        ui.painter(),
        Icon::Search,
        Pos2::new(rect.left() + 15., rect.center().y),
        13.,
        palette.tone(Tone::FAINT),
    );
    if !text.is_empty() {
        let clear = Rect::from_center_size(
            Pos2::new(rect.right() - 14., rect.center().y),
            Vec2::splat(20.),
        );
        let hit = ui
            .interact(clear, response.id.with("clear"), Sense::click())
            .on_hover_text("Clear the search")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let tint = palette.tone(if hit.hovered() {
            Tone::TEXT
        } else {
            Tone::MUTED
        });
        icons::paint_at(ui.painter(), Icon::Close, clear.center(), 11., tint);
        if hit.clicked() {
            text.clear();
        }
    }
    response
}

#[cfg(test)]
#[path = "widgets_editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
mod dropdown_layout_tests {
    use super::*;
    use egui::accesskit::{Rect, Role};

    /// In a [`dropdown_row`] the label sits on the drop-down's middle and a
    /// button is as tall as the drop-down; after the row, and after a
    /// drop-down drawn in [`keep_style`], widgets keep their own height.
    #[test]
    fn dropdown_rows_line_up_and_leave_the_style_as_they_found_it() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut choice = 0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = ui.button("Reference");
            dropdown_row(ui, |ui| {
                ui.label("Deghost");
                dropdown(ui, "row")
                    .selected_text("Low")
                    .show_ui(ui, |ui| ui.selectable_value(&mut choice, 1, "High"));
                let _ = ui.button("In the row");
            });
            let _ = ui.button("After the row");
            ui.horizontal(|ui| {
                keep_style(ui, |ui| {
                    dropdown(ui, "kept")
                        .selected_text("Medium")
                        .show_ui(ui, |ui| ui.selectable_value(&mut choice, 2, "High"));
                });
                let _ = ui.button("After the drop-down");
            });
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.expect("on");
        let node = |role: Role, name: &str| {
            update
                .nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.role() == role && (n.label() == Some(name) || n.value() == Some(name)))
                .and_then(|n| n.bounds())
                .unwrap_or_else(|| panic!("no {name}"))
        };
        let middle = |r: Rect| (r.y0 + r.y1) / 2.;
        let height = |r: Rect| r.y1 - r.y0;
        let near = |a: f64, b: f64| (a - b).abs() <= 1.;
        let (label, combo) = (node(Role::Label, "Deghost"), node(Role::ComboBox, "Low"));
        let plain = height(node(Role::Button, "Reference"));
        assert!(near(middle(label), middle(combo)), "{label:?} {combo:?}");
        assert!(near(height(combo), DROPDOWN_HEIGHT.into()), "{combo:?}");
        let in_row = node(Role::Button, "In the row");
        assert!(near(height(in_row), height(combo)), "{in_row:?}");
        for after in ["After the row", "After the drop-down"] {
            let button = node(Role::Button, after);
            assert!(near(height(button), plain), "{after}: {button:?}");
        }
    }

    #[test]
    fn paint_spinner_requests_throttled_repaint() {
        let ctx = egui::Context::default();
        let mut delay = std::time::Duration::ZERO;
        // Run past egui's initial startup frames before sampling `repaint_delay`.
        for time in [0., 0.05, 0.1, 0.15, 0.2] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    super::spinner(ui, 14.);
                });
            });
            output.textures_delta.clear();
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert!(
            delay >= std::time::Duration::from_millis(25)
                && delay <= std::time::Duration::from_millis(50),
            "expected throttled spinner repaint in [25ms, 50ms], got {delay:?}"
        );
    }
}

/// A long job's progress in the top bar: `line` above a bar `fraction` full
/// (0 to 1), and with `cancel` (an id salt and its hover text) a close
/// button beside it. Whether that button was clicked.
pub(in crate::app) fn bar_progress(
    ui: &mut egui::Ui,
    line: &str,
    fraction: f32,
    cancel: Option<(&str, &str)>,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(230., 28.), Sense::hover());
    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left(), rect.top() + 7.),
        egui::Align2::LEFT_CENTER,
        line,
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::SOFT),
    );
    let bar = Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + 17.),
        Vec2::new(rect.width() - 26., 4.),
    );
    painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
    painter.rect_filled(
        Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction.clamp(0., 1.), 4.)),
        2.,
        Color32::from_rgb(110, 150, 190),
    );
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(200));
    let Some((salt, hover)) = cancel else {
        return false;
    };
    let close = Rect::from_center_size(
        egui::pos2(rect.right() - 9., rect.center().y),
        Vec2::splat(18.),
    );
    let response = ui
        .interact(close, ui.id().with(salt), Sense::click())
        .on_hover_text(hover);
    let color = palette.tone(if response.hovered() {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    });
    icons::paint_at(ui.painter(), Icon::Close, close.center(), 13., color);
    response.clicked()
}
