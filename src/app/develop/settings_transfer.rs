//! Copy Settings, Paste Settings and Paste from Previous UI and `Editor` wiring
//! (data types live in [`super::settings_transfer_state`]).
pub(in crate::app) use super::settings_transfer_state::{
    Clipboard, CopyChoice, CopyDialog, PresetForm, Settings, Transfer,
};
use crate::app::develop::group_checklist::{self, GroupsFor};
use crate::app::ui::design::{self, Tone, button, inset, space, text};
use crate::app::ui::widgets::{modal_frame, primary_button};
use crate::app::{Editor, ui::theme};
use crate::camera_data::Metadata;
use crate::model::settings_groups::{self, GroupSelection, Source, Target};
use eframe::egui::{self, Color32, Vec2};

impl Editor {
    /// The open photo's settings, once its camera is known.
    pub(in crate::app) fn current_settings(&self) -> Option<Settings> {
        Some(Settings {
            recipe: self.core.document.edit.recipe().clone(),
            metadata: self.document_metadata()?,
        })
    }
    /// The header's metadata, or the decoded image's while the header is pending.
    pub(in crate::app) fn document_metadata(&self) -> Option<Metadata> {
        self.core
            .document
            .metadata
            .clone()
            .or_else(|| self.core.document.full().map(|im| im.metadata.clone()))
    }
    /// Copies the open photo's settings for Paste, which applies only `groups`.
    pub(in crate::app) fn copy_settings(&mut self, groups: GroupSelection) {
        let Some(settings) = self.current_settings() else {
            return;
        };
        self.core.clipboard = Some(Clipboard { settings, groups });
        self.core.messages.note("Settings copied");
    }
    /// Opens Copy Settings, or New Develop Preset, with the groups Copy chose
    /// last time.
    pub(in crate::app) fn open_copy_dialog(&mut self, purpose: Transfer) {
        // Every mask of this photo, whatever an earlier Copy left out: the
        // masks are chosen for one copy.
        let mut groups = self.core.session.copy_groups.clone();
        *groups.masks_mut() = Default::default();
        self.modal = Some(crate::app::Modal::CopySettings(CopyDialog {
            purpose,
            groups,
            preset: PresetForm::default(),
        }));
    }
    /// Copy Settings, or New Develop Preset: the groups to take, listed as
    /// Sync Scope lists them ([`group_checklist`]), and Cancel and Copy.
    pub(in crate::app) fn copy_dialog_window(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        let Some(crate::app::Modal::CopySettings(dialog)) = &mut self.modal else {
            return;
        };
        // Return is the primary button, as in Lightroom; it is taken before the
        // dialog draws so a focused checkbox or button does not also act on it.
        // Space still presses the focused one, and an open group list keeps Return.
        let confirm = !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut choice = confirm.then_some(CopyChoice::Confirm);
        let response = egui::Modal::new(egui::Id::new("copy-settings"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, dialog.purpose.title());
                ui.set_width(group_checklist::WIDTH);
                let (offered, default_hover) = match dialog.purpose {
                    Transfer::Copy => (
                        GroupsFor::Photos,
                        "Go back to Copy's default: everything but Upright Transforms, \
                         Spot Removal, Infrared Dust Removal and Masking",
                    ),
                    Transfer::NewPreset => (
                        GroupsFor::Preset,
                        "Go back to the default: everything but Spot Removal and Masking",
                    ),
                };
                let title = egui::RichText::new(dialog.purpose.title())
                    .size(text::TITLE)
                    .color(palette.tone(Tone::STRONG));
                group_checklist::heading(
                    ui,
                    title,
                    &mut dialog.groups,
                    GroupSelection::default(),
                    default_hover,
                    offered,
                );
                ui.add_space(space::XL);
                if dialog.purpose == Transfer::NewPreset {
                    preset_fields(ui, &mut dialog.preset, &self.core.presets.library);
                    ui.add_space(space::L);
                }
                // The list scrolls in a short window, so the buttons stay in view.
                let height = (ctx.content_rect().height() * 0.85 - 130.).max(160.);
                let fill = palette.tone(Tone::CARD);
                // A preset holds Masking whole: it lists no masks.
                let masks = match offered {
                    GroupsFor::Photos => Some(group_checklist::MaskRow::of(
                        &self.core.document.edit.recipe().masks,
                    )),
                    GroupsFor::Preset => None,
                };
                group_checklist::show(
                    ui,
                    &mut dialog.groups,
                    masks.as_deref(),
                    height,
                    offered,
                    fill,
                );
                ui.add_space(space::XL);
                // As Sync Now, the action is off while nothing is checked, and
                // says why.
                let can_confirm = group_checklist::any_checked(&dialog.groups, offered);
                if !can_confirm {
                    choice = choice.filter(|c| *c != CopyChoice::Confirm);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui
                        .add_enabled_ui(can_confirm, |ui| {
                            primary_button(ui, dialog.purpose.button())
                        })
                        .inner
                        .clicked()
                    {
                        choice = Some(CopyChoice::Confirm);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(CopyChoice::Cancel);
                    }
                    if !can_confirm {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(dialog.purpose.nothing_checked())
                                    .size(text::SMALL)
                                    .color(palette.tone(Tone::SECONDARY)),
                            );
                        });
                    }
                });
            });
        if response.should_close() {
            choice = Some(CopyChoice::Cancel);
        }
        if let Some(choice) = choice {
            self.close_copy_dialog(choice);
        }
    }
    /// Copy keeps the groups chosen for Paste, and starts the next dialog from
    /// them. A new preset's groups are its own and leave Copy's as they were.
    pub(in crate::app) fn close_copy_dialog(&mut self, choice: CopyChoice) {
        let Some(crate::app::Modal::CopySettings(dialog)) = self
            .modal
            .take_if(|m| matches!(m, crate::app::Modal::CopySettings(_)))
        else {
            return;
        };
        if choice == CopyChoice::Cancel {
            return;
        }
        match dialog.purpose {
            Transfer::Copy => {
                let mut kept = dialog.groups.clone();
                *kept.masks_mut() = Default::default();
                self.core.session.copy_groups = kept;
                let _ = self.save_session();
                self.copy_settings(dialog.groups);
            }
            Transfer::NewPreset => self.create_preset(&dialog.preset, &dialog.groups),
        }
    }
    /// Carries out a click on the filmstrip bar's [`TransferButtons`].
    pub(in crate::app) fn transfer_clicked(&mut self, click: TransferClick) {
        match click {
            TransferClick::Copy => self.open_copy_dialog(Transfer::Copy),
            TransferClick::Paste => self.paste_settings(),
            TransferClick::Sync => self.sync_now(),
            TransferClick::Scope => self.toggle_sync_scope(),
            TransferClick::AutoSync => self.toggle_auto_sync(),
        }
    }
    /// Pastes the copied settings, in the groups Copy chose, to every selected
    /// photo, as Lightroom (not Lightroom Classic) and Capture One do: in
    /// Develop to the open photo as a History step, and to the others selected
    /// with it as a batch joined to that step in one Undo; in the Library to
    /// the selection, as a batch. Auto Sync and its scope play no part: the
    /// others get everything Copy chose, not only the groups of the scope.
    pub(in crate::app) fn paste_settings(&mut self) {
        let Some(Clipboard { settings, groups }) = self.core.clipboard.clone() else {
            return;
        };
        match self.core.module {
            crate::app::Module::Library => self.start_paste(settings, groups, false),
            crate::app::Module::Develop => {
                // The open photo takes its share first, which it can't until
                // it has loaded: the others wait with it rather than go alone.
                if self.document_metadata().is_none() {
                    if self.core.document.catalog_photo.is_some() {
                        self.core
                            .messages
                            .note("Paste waits for the photo to open: try again in a moment");
                    }
                    return;
                }
                if self.open_paste_needs_model(&settings, &groups) {
                    self.start_paste_with_open_in_batch(settings, groups);
                } else if self.paste_others().is_empty() {
                    self.apply_settings(&settings, &groups, "Paste Settings");
                } else {
                    self.start_paste(settings, groups, true);
                }
            }
        }
    }
    /// Whether pasting `settings` in `groups` onto the photo open in Develop
    /// needs an automatic AI mask (`Subject`/`Sky`) that an enabled extension
    /// can generate, so the open photo should run through the async Paste batch
    /// instead of the synchronous UI-thread path. Offline editable previews and
    /// protected edits stay on the local path so other settings still paste.
    fn open_paste_needs_model(&self, settings: &Settings, groups: &GroupSelection) -> bool {
        if self.core.document.catalog_photo.is_none()
            || self.core.library.is_none()
            || self.core.document.opened_from_copy()
            || self.core.document.edit.save_state().is_protected()
        {
            return false;
        }
        let Some(meta) = self.document_metadata() else {
            return false;
        };
        settings_groups::needed_mask_features(
            Source {
                recipe: &settings.recipe,
                metadata: &settings.metadata,
            },
            self.core.document.edit.recipe(),
            groups,
            &meta,
        )
        .into_iter()
        .any(|f| {
            self.core
                .extensions
                .mask_generator(f, false)
                .is_ok_and(|offer| offer.takes_none())
        })
    }
    /// Lightroom's Paste Settings from Previous: the settings of the photo open before
    /// this one, with the groups Paste uses by default.
    pub(in crate::app) fn paste_previous(&mut self) {
        if let Some(previous) = self.core.previous_settings.clone() {
            self.apply_settings(&previous, &GroupSelection::default(), "Paste from Previous");
        }
    }
    /// `from`'s settings in `groups` over the open photo's, as one History step.
    pub(in crate::app) fn apply_settings(
        &mut self,
        from: &Settings,
        groups: &GroupSelection,
        step: &str,
    ) {
        let Some(metadata) = self.document_metadata() else {
            return;
        };
        let out = settings_groups::transfer(
            Source {
                recipe: &from.recipe,
                metadata: &from.metadata,
            },
            self.core.document.edit.recipe(),
            groups,
            Target {
                metadata: &metadata,
                profiles: &self.core.document.profiles,
            },
            &self.core.libraries.lensfun,
        );
        self.replace_edit(out.recipe, Some(crate::app::history::Step::new(step, "")));
        let mut masks = settings_groups::MaskTally::default();
        masks.add(&out.masks);
        // What could not go as asked warns; what became of the masks is said.
        let warn = masks.any_left_off() || !out.notes.is_empty();
        let said = std::iter::once("Settings pasted".to_string())
            .chain(masks.sentences(false))
            .chain(out.notes)
            .collect::<Vec<_>>()
            .join(" · ");
        if warn {
            self.core.messages.warn(said);
        } else {
            self.core.messages.note(said);
        }
    }
}

/// Develop's Copy, Paste and Sync buttons and the Auto Sync switch at the
/// left of the filmstrip's bar, as they can be used now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransferButtons {
    pub(crate) can_copy: bool,
    pub(crate) can_paste: bool,
    /// How many photos Paste writes: the open photo and the others selected.
    pub(crate) paste_targets: usize,
    pub(crate) auto_sync: bool,
    /// The other selected photos Sync writes the scope to.
    pub(crate) sync_targets: usize,
    /// Why Sync can't run now; `None` when it can.
    pub(crate) sync_blocked: Option<&'static str>,
    /// The Sync Scope popover is open.
    pub(crate) scope_open: bool,
    /// Auto Sync has been writing the other photos for a while.
    pub(crate) syncing: bool,
}
/// A click on one of the [`TransferButtons`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransferClick {
    Copy,
    Paste,
    /// Sync, the split button's main part: the whole scope to the other
    /// selected photos, now.
    Sync,
    /// The arrow joined to Sync, opening or closing the Sync Scope popover.
    Scope,
    /// The switch beside Sync turning Auto Sync on or off. It never writes by
    /// itself.
    AutoSync,
}
/// How the buttons are drawn: with their labels, or as icons when the bar is short
/// of room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonSize {
    Labelled,
    Icons,
}
/// An icon button's width.
const ICON_BUTTON: f32 = 28.;
/// The width of the arrow joined to Sync.
const ARROW: f32 = 18.;
/// The line between Sync and its arrow.
const JOIN: f32 = 1.;
/// The Auto Sync switch's width, as [`widgets::switch`] draws it.
///
/// [`widgets::switch`]: crate::app::ui::widgets::switch
const SWITCH: f32 = 26.;
/// What the switch's label reads.
const AUTO: &str = "Auto Sync";
/// What Sync reads.
const SYNC: &str = "Sync";
const INDICATOR: f32 = 16.;
const SPINNER: f32 = 12.;
impl TransferButtons {
    /// The width the row takes at `size`.
    pub(crate) fn width(self, ui: &egui::Ui, size: ButtonSize) -> f32 {
        let buttons = match size {
            ButtonSize::Labelled => {
                label_width(ui, "Copy…")
                    + label_width(ui, "Paste")
                    + label_width(ui, SYNC)
                    + text_width(ui, AUTO)
                    + space::XS
            }
            ButtonSize::Icons => 3. * ICON_BUTTON,
        };
        buttons + ARROW + JOIN + SWITCH + INDICATOR + 2. * space::XS + 2. * space::S
    }
    /// Copy…, Paste, Sync as a split button, and the Auto Sync switch. Sync
    /// writes the scope to the other selected photos at once; its arrow opens
    /// the Sync Scope popover. With their labels or as icons, each named for
    /// screen readers. Returns a click, and where the split button is.
    pub(crate) fn show(
        self,
        ui: &mut egui::Ui,
        size: ButtonSize,
    ) -> (Option<TransferClick>, Option<egui::Rect>) {
        use crate::app::shell::shortcuts::keys_text;
        let mut click = None;
        ui.spacing_mut().item_spacing.x = space::XS;
        let copy = format!("Copy settings · {}", keys_text("Cmd+Shift+C"));
        if bar_button(ui, "Copy…", "Copy…", size, 5, self.can_copy)
            .on_hover_text(copy)
            .clicked()
        {
            click = Some(TransferClick::Copy);
        }
        // The labels stay as they are whatever is selected; how many photos
        // Paste and Sync write is in their hover tips, beside the bar's own
        // count of the selection.
        let paste = match (self.can_paste, self.paste_targets) {
            (false, _) => "Copy settings first".into(),
            (true, 0 | 1) => format!("Paste settings · {}", keys_text("Cmd+Shift+V")),
            (true, n) => format!(
                "Paste settings to {n} photos · {}",
                keys_text("Cmd+Shift+V")
            ),
        };
        if bar_button(ui, "Paste", "Paste", size, 6, self.can_paste)
            .on_hover_text(paste)
            .clicked()
        {
            click = Some(TransferClick::Paste);
        }
        ui.add_space(space::S - space::XS);
        let (button, arrow) = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.x = JOIN;
                (self.sync_button(ui, size), self.scope_arrow(ui))
            })
            .inner;
        let anchor = button.rect.union(arrow.rect);
        if self.scope_open {
            open_tab(ui, anchor, arrow.rect.left());
        }
        self.paint_sync(ui, &button, size);
        self.paint_arrow(ui, &arrow);
        let hover = match self.sync_blocked {
            Some(reason) => reason.to_string(),
            None => format!(
                "Sync the checked settings to {}",
                crate::app::formatting::plural(self.sync_targets, "photo", "photos")
            ),
        };
        if button.on_hover_text(hover).clicked() {
            click = Some(TransferClick::Sync);
        }
        if arrow
            .on_hover_text(format!("Sync Scope · {}", keys_text("Cmd+Shift+S")))
            .clicked()
        {
            click = Some(TransferClick::Scope);
        }
        ui.add_space(space::S - space::XS);
        let hover = format!(
            "Auto Sync: edits go to the selected photos too · {}",
            keys_text("Cmd+Option+Shift+A")
        );
        if self
            .auto_sync_switch(ui, size)
            .on_hover_text(hover)
            .clicked()
        {
            click = Some(TransferClick::AutoSync);
        }
        // Held at its width, so nothing after it moves when it shows.
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(INDICATOR, design::size::CONTROL),
            egui::Sense::hover(),
        );
        if self.syncing {
            crate::app::ui::widgets::paint_spinner(
                ui,
                egui::Rect::from_center_size(rect.center(), Vec2::splat(SPINNER)),
                None,
            );
            response.on_hover_text("Auto Sync is writing the other photos");
        }
        (click, Some(anchor))
    }
    /// Sync, the split button's main part. Its label is painted by
    /// [`Self::paint_sync`], over the popover's tab when that is open.
    fn sync_button(self, ui: &mut egui::Ui, size: ButtonSize) -> egui::Response {
        use crate::app::ui::widgets::{Joined, toolbar_segment};
        let enabled = self.sync_blocked.is_none();
        let width = match size {
            ButtonSize::Labelled => label_width(ui, SYNC),
            ButtonSize::Icons => ICON_BUTTON,
        };
        let size_vec = Vec2::new(width, design::size::CONTROL);
        let response = toolbar_segment(ui, "", size_vec, false, enabled, 0, Joined::Left);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, SYNC));
        response
    }
    /// Sync's label, or its icon when the bar is short of room.
    fn paint_sync(self, ui: &egui::Ui, button: &egui::Response, size: ButtonSize) {
        let palette = theme::palette(ui.ctx());
        let color = palette.tone(if self.sync_blocked.is_some() {
            Tone::OUTLINE_STRONG
        } else if button.hovered() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        match size {
            ButtonSize::Labelled => {
                ui.painter().text(
                    button.rect.center(),
                    egui::Align2::CENTER_CENTER,
                    SYNC,
                    egui::FontId::proportional(text::LABEL),
                    color,
                );
            }
            ButtonSize::Icons => crate::app::ui::icons::paint_at(
                ui.painter(),
                crate::app::ui::icons::Icon::Sync,
                button.rect.center(),
                15.,
                color,
            ),
        }
    }
    /// The Auto Sync switch, with its label when the bar has room for it.
    /// A click on either turns it.
    fn auto_sync_switch(self, ui: &mut egui::Ui, size: ButtonSize) -> egui::Response {
        let switch = crate::app::ui::widgets::switch(ui, self.auto_sync, AUTO);
        if size == ButtonSize::Icons {
            return switch;
        }
        let palette = theme::palette(ui.ctx());
        let (rect, label) = ui.allocate_exact_size(
            Vec2::new(text_width(ui, AUTO), design::size::CONTROL),
            egui::Sense::click(),
        );
        let color = palette.tone(if switch.hovered() || label.hovered() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            AUTO,
            egui::FontId::proportional(text::LABEL),
            color,
        );
        switch | label.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
    /// The arrow joined to Sync. Its chevron is painted by
    /// [`Self::paint_arrow`].
    fn scope_arrow(self, ui: &mut egui::Ui) -> egui::Response {
        use crate::app::ui::widgets::{Joined, toolbar_segment};
        let size = Vec2::new(ARROW, design::size::CONTROL);
        let arrow = toolbar_segment(ui, "", size, false, true, 0, Joined::Right);
        arrow.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Sync Scope")
        });
        arrow
    }
    /// The arrow's chevron, lit while the popover is open.
    fn paint_arrow(self, ui: &egui::Ui, arrow: &egui::Response) {
        let palette = theme::palette(ui.ctx());
        let color = palette.tone(if arrow.hovered() || self.scope_open {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::ChevronUp,
            arrow.rect.center(),
            10.,
            color,
        );
    }
}
/// The split button at `rect` while the Sync Scope popover is open over it:
/// in the popover's fill and outline, square at the top, so the two read as
/// one shape, with a line at `join` still parting Sync from its arrow. The
/// popover clears the line between them ([`crate::app::develop::sync_scope`]).
fn open_tab(ui: &egui::Ui, rect: egui::Rect, join: f32) {
    let visuals = ui.visuals();
    let r = design::radius::CONTROL as u8;
    let corners = egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: r,
        se: r,
    };
    ui.painter().rect(
        rect,
        corners,
        visuals.window_fill(),
        visuals.window_stroke(),
        egui::StrokeKind::Inside,
    );
    let inset = space::XS;
    ui.painter().vline(
        join - JOIN / 2.,
        (rect.top() + inset)..=(rect.bottom() - inset),
        visuals.window_stroke(),
    );
}
/// The width of a bar button labelled `label`.
fn label_width(ui: &egui::Ui, label: &str) -> f32 {
    text_width(ui, label) + 2. * space::M
}
/// The width of `label` in the bar's type.
fn text_width(ui: &egui::Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            label.to_string(),
            egui::FontId::proportional(text::LABEL),
            Color32::WHITE,
        )
        .size()
        .x
}
/// A button of the filmstrip's bar, as the Library's bars draw theirs: as wide as
/// its label, or as its `icon` alone.
fn bar_button(
    ui: &mut egui::Ui,
    label: &str,
    name: &str,
    size: ButtonSize,
    icon: u8,
    enabled: bool,
) -> egui::Response {
    match size {
        ButtonSize::Labelled => {
            let width = label_width(ui, label);
            bar_button_sized(ui, label, name, width, 0, enabled)
        }
        ButtonSize::Icons => bar_button_sized(ui, "", name, ICON_BUTTON, icon, enabled),
    }
}
/// A bar button `width` wide, showing `label`, or `icon` when it has none, and
/// named `name`.
fn bar_button_sized(
    ui: &mut egui::Ui,
    label: &str,
    name: &str,
    width: f32,
    icon: u8,
    enabled: bool,
) -> egui::Response {
    let icon = if label.is_empty() { icon } else { 0 };
    let response = crate::app::ui::widgets::toolbar_action_sized(
        ui,
        label,
        Vec2::new(width, design::size::CONTROL),
        false,
        enabled,
        icon,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response
}

/// The width of New Develop Preset's label column.
const PRESET_LABEL: f32 = 96.;

/// New Develop Preset's name and group; the group can be typed or picked from
/// the groups presets already use. The labels start at the dialog's left edge
/// and the fields end at its right, in line with the list of settings and the
/// buttons, rather than in [`widgets::form_row`]'s right-aligned column.
///
/// [`widgets::form_row`]: crate::app::ui::widgets::form_row
fn preset_fields(ui: &mut egui::Ui, form: &mut PresetForm, library: &crate::presets::Library) {
    use crate::app::ui::widgets::{dropdown, dropdown_text_edit, keep_style, named_menu};
    preset_row(ui, "Preset Name", |ui| {
        ui.add(dropdown_text_edit(&mut form.name).desired_width(ui.available_width()));
    });
    preset_row(ui, "Group", |ui| {
        let mut groups: Vec<&str> = library
            .presets
            .iter()
            .filter(|p| !p.builtin)
            .map(|p| p.group.as_str())
            .filter(|g| !g.is_empty())
            .collect();
        groups.sort_unstable();
        groups.dedup();
        // The drop-down first, at the right edge, so the field fills what's left.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            keep_style(ui, |ui| {
                named_menu(
                    dropdown(ui, "preset-group")
                        .selected_text("")
                        .width(24.)
                        .show_ui(ui, |ui| {
                            for group in groups {
                                if ui.selectable_label(form.group == group, group).clicked() {
                                    form.group = group.to_string();
                                }
                            }
                        }),
                    "Existing groups",
                )
            });
            ui.add(dropdown_text_edit(&mut form.group).desired_width(ui.available_width()));
        });
    });
}

/// One of New Develop Preset's rows: `label`, left-aligned in its column, on
/// the middle of the controls `contents` draws after it. The label is put
/// once the row is drawn, as only then is its height known.
fn preset_row(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    let row = ui
        .horizontal(|ui| {
            ui.add_space(PRESET_LABEL);
            contents(ui);
        })
        .response
        .rect;
    let palette = theme::palette(ui.ctx());
    let column = egui::Rect::from_min_size(row.min, Vec2::new(PRESET_LABEL, row.height()));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(column).layout(layout),
        |ui| {
            ui.label(
                egui::RichText::new(label)
                    .size(text::BODY)
                    .color(palette.tone(Tone::SECONDARY)),
            );
        },
    );
}

#[cfg(test)]
#[path = "settings_transfer_editor_tests.rs"]
mod editor_tests;
