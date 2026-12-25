//! The Basic panel: Auto, Treatment, Profile (with its imports, the community
//! profile offer and Fit Camera Look), White Balance, Tone and Presence.
use super::super::{
    SWITCH, SWITCH_TRACK_INSET, basic_control, profile_menu, profile_offer, subheading, switch_row,
};
use super::Action;
use crate::app::develop::clipping;
use crate::app::develop::panels::basic_keys;
use crate::app::develop::profile_download::{CameraDefault, Offer};
use crate::app::develop::state::{AltView, Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::presets::profile_manager::MenuChoices;
use crate::app::ui::design::{Tone, size, space};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    SliderEvent, adjustment_section, control_left, slider_with, toolbar_action_sized,
};
use crate::app::worker::AutoKind;
use crate::camera_data::Metadata;
use crate::camera_profiles::{CameraProfile, Groups};
use crate::import::ImportKind;
use crate::model::params::ParameterId;
use crate::model::recipe::{Recipe, Treatment};
use crate::model::white_balance::NamedWhiteBalance;
use eframe::egui::{self, Pos2, Rect, Sense, Vec2};
use std::path::PathBuf;
use std::sync::Arc;

/// What the Basic panel shows of the open photo and the editor this frame.
#[derive(Clone, Copy)]
pub(in crate::app::develop::panels::inspector) struct View<'a> {
    pub metadata: Option<&'a Metadata>,
    pub profiles: &'a [Arc<CameraProfile>],
    pub profile_errors: &'a [String],
    pub profile_groups: &'a Groups,
    /// The Profile menu's hidden groups and favourites.
    pub menu_choices: &'a MenuChoices,
    /// Adobe's installed profiles for this camera, offered for import.
    pub adobe: &'a [PathBuf],
    /// Whether the catalogue has community profiles for this camera.
    pub community_profiles: bool,
    pub community_offer: Option<&'a Offer>,
    pub camera_default: Option<&'a CameraDefault>,
    /// A conversion to black & white waiting for the photo to decode.
    pub pending_treatment: Option<Treatment>,
    /// Auto needs the decoded photo, and runs one estimate at a time.
    pub auto_ready: bool,
    pub auto_in_effect: bool,
    pub can_fit_camera_look: bool,
    /// Why Fit Camera Look is off for the open photo, said on its disabled item.
    pub fit_camera_look_unavailable: Option<&'static str>,
    /// What the viewport shows of an HDR edit.
    pub hdr: &'a crate::app::develop::hdr_preview::Presentation,
    /// What it shows of each side beside the edit, named: Before or the reference.
    pub hdr_second: &'a [(&'static str, crate::app::develop::hdr_preview::Presentation)],
    /// How HDR edits render SDR outputs and previews (from Preferences).
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
}

/// Draws the panel.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    facts: &View<'_>,
) -> Vec<Action> {
    let View {
        metadata,
        profiles,
        profile_errors,
        profile_groups,
        menu_choices,
        adobe,
        community_profiles,
        community_offer,
        camera_default,
        pending_treatment,
        auto_ready,
        auto_in_effect,
        can_fit_camera_look,
        fit_camera_look_unavailable,
        hdr,
        hdr_second,
        sdr_rendition,
    } = *facts;
    // A JPEG, TIFF or PNG: its Embedded profile, and relative white balance.
    let rendered = metadata.is_some_and(|m| m.is_rendered());
    let mut actions = Vec::new();
    if adjustment_section(ui, step, "Basic", |ui, step| {
        // Lightroom's Treatment, above the profile, as a Black & White switch; V
        // turns it too. HDR's switch shares the row, as Lightroom's HDR button
        // shares Treatment's.
        // A conversion waiting for the photo to decode shows as made.
        let shown = pending_treatment.unwrap_or_else(|| r.treatment());
        let mut treatment = shown;
        // Raws, and HDR files; an SDR JPEG, PNG or TIFF has no HDR to give. Before
        // its metadata is read, a photo is checked as a raw, as it was before.
        let raw = Metadata::default();
        let hdr_photo = metadata.filter(|m| !m.is_rendered() || m.hdr_source.is_some());
        let offers_hdr = metadata.is_none() || hdr_photo.is_some();
        ui.add_space(space::S);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), size::FIELD), Sense::hover());
        let black_white = treatment == Treatment::BlackWhite;
        if labelled_switch(
            ui,
            row,
            false,
            black_white,
            "Black & White",
            "Convert the photo to black and white · V",
        ) {
            treatment = if black_white {
                Treatment::Color
            } else {
                Treatment::BlackWhite
            };
        }
        if offers_hdr
            && labelled_switch(
                ui,
                row,
                true,
                r.hdr.enabled,
                "HDR",
                "Edit in HDR: highlights above white are kept for HDR exports. \
                 The photo is shown as its SDR rendition.",
            )
        {
            r.hdr.enabled = !r.hdr.enabled;
        }
        if treatment != shown {
            actions.push(Action::Treatment(treatment));
        }
        if offers_hdr {
            let mut visualize = view.visualize_hdr;
            hdr_options(
                ui,
                r,
                &mut view.sdr_preview,
                &mut visualize,
                hdr_photo.unwrap_or(&raw),
                hdr,
                hdr_second,
                sdr_rendition,
            );
            view.set_visualize_hdr(visualize);
        } else {
            // Beside a reference photo in HDR, still say what it shows.
            second_side_note(ui, false, hdr_second);
        }
        let old_profile = r.profile.clone();
        // Without a profile the matrix path renders through the DNG default look.
        let matrix = "Default (camera matrix)";
        inline_control_row(ui, "Profile", |ui, menu_width, side| {
            ui.allocate_ui(Vec2::new(menu_width, side), |ui| {
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown_of_height(ui, "camera-profile", side)
                        .width(menu_width)
                    // Leave room for the import actions as well as the profiles.
                    .height(size::MENU * 12.)
                    .selected_text(r.profile.as_ref().map_or_else(
                        || matrix.to_owned(),
                        |p| profile_groups.entry(p).title,
                    ))
                    .show_ui(ui, |ui| {
                    if !rendered && ui.selectable_value(&mut r.profile, None, matrix).hovered() {
                        actions.push(Action::ProfileHovered(None));
                    }
                    if let Some(profile) = profile_menu::items(
                        ui,
                        &mut r.profile,
                        profiles,
                        profile_groups,
                        menu_choices,
                    ) {
                        actions.push(Action::ProfileHovered(Some(profile)));
                    }
                    if rendered {
                        return;
                    }
                    ui.separator();
                    if community_profiles
                        && ui
                            .button("Show community profiles for this camera")
                            .on_hover_text("Free camera profiles made for this camera by other projects, which you can download and apply")
                            .clicked()
                    {
                        actions.push(Action::ShowCommunityProfiles);
                        ui.close();
                    }
                    if !adobe.is_empty()
                        && ui
                            .button("Import Adobe profiles for this camera")
                            .on_hover_text(format!(
                                "Adds Adobe Standard and the Camera Matching profiles from Lightroom's installation ({} files), which Adobe Color and the other Adobe looks build on.",
                                adobe.len()
                            ))
                            .clicked()
                    {
                        actions.push(Action::ImportAdobe);
                        ui.close();
                    }
                    if ui
                        .button("Import profiles…")
                        .on_hover_text("Import DCP camera profiles and XMP look profiles. Select the matching base DCP and XMP together.")
                        .clicked()
                    {
                        actions.push(Action::ImportProfiles);
                        ui.close();
                    }
                    if ui
                        .button("Import profiles from folder…")
                        .on_hover_text("Import every DCP profile and XMP look in a folder and its subfolders")
                        .clicked()
                    {
                        actions.push(Action::ImportFolder(ImportKind::CameraProfiles));
                        ui.close();
                    }
                    if ui
                        .button("Import LUTs…")
                        .on_hover_text("Import .cube and HaldCLUT .png LUTs as looks, choosing the color space they expect first")
                        .clicked()
                    {
                        actions.push(Action::ImportLuts);
                        ui.close();
                    }
                    if ui
                        .button("Manage Profiles…")
                        .on_hover_text("Rename, regroup or remove imported profiles and LUTs, hide groups from this menu and choose favorites")
                        .clicked()
                    {
                        actions.push(Action::ManageProfiles);
                        ui.close();
                    }
                    ui.separator();
                    let mut fit = ui
                        .add_enabled(can_fit_camera_look, egui::Button::new("Fit Camera Look"))
                        .on_hover_text("Fits a look to this photo's own JPEG preview, the camera's rendering of it, and uses it as the profile: Camera Look (fitted). It is saved with the edit; fitting again makes a new one.");
                    if let Some(why) = fit_camera_look_unavailable {
                        fit = fit.on_disabled_hover_text(why);
                    }
                    if fit.clicked() {
                        actions.push(Action::FitCameraLook);
                        ui.close();
                    }
                    }), "Profile");
            });
            if trailing_icon_button(
                ui,
                side,
                crate::app::ui::icons::Icon::Looks,
                "Browse looks",
                false,
            )
            .on_hover_text("Browse looks: every profile and look as a thumbnail of this photo")
            .clicked()
            {
                actions.push(Action::BrowseLooks);
            }
        });
        // The offer goes quiet once its profile is applied, unless it was asked for.
        let clicked = match (camera_default, community_offer) {
            (applied, Some(offer)) => profile_offer::card(ui, offer, applied),
            (Some(applied), None) => profile_offer::follow_up(ui, applied),
            (None, None) => None,
        };
        if let Some(action) = clicked {
            actions.push(Action::Offer(action));
        }
        // Lightroom's Profile Amount, under the profile. It shows only for a profile
        // that has one; Lightroom shows it dimmed for the others instead.
        if r.profile.as_ref().is_some_and(|p| p.supports_amount()) {
            ui.push_id("profile-amount", |ui| {
                slider_with(
                    ui,
                    step,
                    "Amount",
                    &mut r.profile_amount,
                    0. ..=2.,
                    1.,
                    Some((100., 0)),
                    None,
                )
            });
        }
        if !profile_errors.is_empty() {
            // Under the controls where both the note and (when shown) the
            // import button fit there, and from the panel's edge in a narrow
            // panel; the note keeps to its button and wraps if even that is
            // too narrow.
            const IMPORT: &str = "Import Adobe base profile";
            let note = format!("{} profiles unavailable", profile_errors.len());
            let note_width = ui
                .painter()
                .layout_no_wrap(
                    note.clone(),
                    egui::TextStyle::Small.resolve(ui.style()),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x;
            let needed = if adobe.is_empty() {
                note_width
            } else {
                note_width.max(crate::app::ui::widgets::button_width(ui, IMPORT))
            };
            let indent = if control_left(ui) + needed <= ui.available_width() {
                control_left(ui)
            } else {
                0.
            };
            ui.horizontal(|ui| {
                if indent > 0. {
                    ui.add_space(indent);
                }
                ui.add(egui::Label::new(egui::RichText::new(note).small()).wrap())
                    .on_hover_text(profile_errors.join("\n"));
            });
            // On a line of its own, so it never widens the panel.
            if !adobe.is_empty() {
                ui.horizontal(|ui| {
                    if indent > 0. {
                        ui.add_space(indent);
                    }
                    if ui.add(egui::Button::new(IMPORT).small().wrap()).clicked() {
                        actions.push(Action::ImportAdobe);
                    }
                });
            }
        }
        if old_profile != r.profile {
            // The menu chose into the settings; the choice is made again as every
            // other place makes it.
            let chosen = std::mem::replace(&mut r.profile, old_profile.clone());
            r.choose_profile(chosen, metadata);
            if metadata.is_some() {
                actions.push(Action::ProfileChanged(old_profile));
            }
        }
        // White balance is its own group below the profile, as in Lightroom.
        ui.add_space(space::XS);
        let as_shot = metadata.map(|m| {
            let mut shot = r.clone();
            shot.reset_white_balance(m);
            (shot.temperature, shot.tint)
        });
        let photo = metadata;
        // A monochrome photo has no white balance: Lightroom disables it.
        let white_balance = basic_keys::enabled(ParameterId::Temperature, photo);
        ui.add_enabled_ui(white_balance, |ui| {
            inline_control_row(ui, "WB", |ui, menu_width, side| {
                // A rendered file's white balance is relative Temp and Tint, which
                // Auto records too; As Shot is 0 and 0.
                let (current, as_shot) = if rendered {
                    (
                        (r.incremental_temperature, r.incremental_tint),
                        Some((0., 0.)),
                    )
                } else {
                    ((r.temperature, r.tint), as_shot)
                };
                let near = |(t, n): (f32, f32)| {
                    (t - current.0).abs() < 1. && (n - current.1).abs() < 0.5
                };
                let selected = if r.auto_white_balance.is_some_and(|[t, n]| near((t, n))) {
                    "Auto"
                } else if as_shot.is_some_and(near) {
                    "As Shot"
                } else if rendered {
                    "Custom"
                } else {
                    NamedWhiteBalance::ALL
                        .into_iter()
                        .find(|w| near((w.values().temperature, w.values().tint)))
                        .map_or("Custom", NamedWhiteBalance::name)
                };
                ui.allocate_ui(Vec2::new(menu_width, side), |ui| {
                    crate::app::ui::widgets::named_menu(
                        crate::app::ui::widgets::dropdown_of_height(ui, "white-balance", side)
                            .width(menu_width)
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(selected == "As Shot", "As Shot")
                            .clicked()
                            && let Some(m) = metadata
                        {
                            r.wb = [1.; 3];
                            r.reset_white_balance(m);
                        }
                        if ui
                            .add_enabled(
                                auto_ready,
                                egui::Button::selectable(selected == "Auto", "Auto"),
                            )
                            .on_hover_text("Make the photo's near-neutral areas neutral")
                            .clicked()
                        {
                            actions.push(Action::Auto(AutoKind::WhiteBalance));
                        }
                        // Kelvin presets are for RAW files, as in Lightroom.
                        let named = if rendered {
                            &[][..]
                        } else {
                            &NamedWhiteBalance::ALL[..]
                        };
                        // A fitted matrix base reads As Shot as D65 whatever the
                        // light: its temperatures are relative, so named whites
                        // would be wrong (imported XMP keeps them as written).
                        let uncalibrated = r
                            .profile
                            .as_ref()
                            .is_some_and(|p| crate::camera_profiles::fitted::is_uncalibrated_base(p));
                        for &named in named {
                            if ui
                                .add_enabled(
                                    !uncalibrated,
                                    egui::Button::selectable(selected == named.name(), named.name()),
                                )
                                .on_disabled_hover_text("This photo has no color data of its own: its Camera Look (fitted) knows the white as shot, not the light's temperature. As Shot, Auto, the selector and Temp and Tint still work.")
                                .clicked()
                                && let Some(m) = metadata
                            {
                                let values = named.values();
                                r.temperature = values.temperature;
                                r.tint = values.tint;
                                r.update_wb(m);
                                r.auto_white_balance = None;
                            }
                        }
                        ui.add_enabled(
                            false,
                            egui::Button::selectable(selected == "Custom", "Custom"),
                        );
                    }), "White balance");
                });
                let picking = view.is(Tool::WhiteBalance);
                if trailing_icon_button(
                    ui,
                    side,
                    crate::app::ui::icons::Icon::Eyedropper,
                    "White balance selector",
                    picking,
                )
                .on_hover_text(
                    "White balance selector (W): click a neutral area of the photo",
                )
                .clicked()
                {
                    view.toggle(Tool::WhiteBalance);
                }
            });
            let moved = view.slider_keys.moved();
            let selected = &mut view.selected_setting;
            if rendered {
                let (temp, tint) = (
                    ParameterId::IncrementalTemperature,
                    ParameterId::IncrementalTint,
                );
                basic_control(ui, step, r, temp, 0., photo, selected, moved);
                basic_control(ui, step, r, tint, 0., photo, selected, moved);
            } else {
                let (default_temp, default_tint) = as_shot.unwrap_or((6500., 0.));
                basic_control(
                    ui,
                    step,
                    r,
                    ParameterId::Temperature,
                    default_temp,
                    photo,
                    selected,
                    moved,
                );
                basic_control(
                    ui,
                    step,
                    r,
                    ParameterId::Tint,
                    default_tint,
                    photo,
                    selected,
                    moved,
                );
            }
        });
        // Auto at the Tone heading's end, as in Lightroom, styled as the
        // toolbar's Before and Clipping.
        let heading = subheading(ui, "Tone");
        let shortcut = if cfg!(target_os = "macos") {
            "⌘⇧U"
        } else {
            "Ctrl+Shift+U"
        };
        let mut auto_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(heading)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        {
            let ui = &mut auto_ui;
            let tip = if auto_in_effect {
                "Auto settings are applied".to_owned()
            } else {
                format!("Set the tone sliders automatically · {shortcut}")
            };
            let auto = toolbar_action_sized(
                ui,
                "Auto",
                Vec2::new(52., size::ROW),
                false,
                auto_ready && !auto_in_effect,
                0,
            );
            if auto.on_hover_text(tip).clicked() {
                actions.push(Action::Auto(AutoKind::Settings));
            }
        }
        for id in [
            ParameterId::Exposure,
            ParameterId::Contrast,
            ParameterId::Highlights,
            ParameterId::Shadows,
            ParameterId::Whites,
            ParameterId::Blacks,
        ] {
            let moved = view.slider_keys.moved();
            let (auto, event) = basic_control(
                ui,
                step,
                r,
                id,
                0.,
                photo,
                &mut view.selected_setting,
                moved,
            );
            if let Some(slider) = auto {
                actions.push(Action::Auto(AutoKind::Slider(slider)));
            }
            // Lightroom's threshold view while the slider is held with Alt; when
            // Develop's detail pass stops drawing it, `Editor::draw` clears
            // `view.alt_view` (`src/app/shell/workspace.rs`).
            if event == SliderEvent::AltHeld
                && let Some(side) = clipping::threshold_side(id)
            {
                view.alt_view = Some(AltView::Threshold(side));
            }
        }
        subheading(ui, "Presence");
        for id in [
            ParameterId::Texture,
            ParameterId::Clarity,
            ParameterId::Dehaze,
            ParameterId::Vibrance,
            ParameterId::Saturation,
        ] {
            let moved = view.slider_keys.moved();
            if let (Some(slider), _) = basic_control(
                ui,
                step,
                r,
                id,
                0.,
                photo,
                &mut view.selected_setting,
                moved,
            ) {
                actions.push(Action::Auto(AutoKind::Slider(slider)));
            }
        }
    }) {
        r.wb = [1.; 3];
        r.tint = 0.;
        if let Some(m) = metadata {
            r.reset_white_balance(m);
        }
        r.effects.monochrome = false;
        // A black & white profile (Adobe Monochrome, which Black & White chooses) would
        // keep the photo black and white: Color leaves it for the photo's default, as
        // the Treatment switch does.
        if crate::model::recipe::is_monochrome(r.profile.as_deref()) {
            actions.push(Action::Treatment(Treatment::Color));
        }
        r.effects.texture = 0.;
        r.effects.clarity = 0.;
        r.effects.dehaze = 0.;
        r.vibrance = 0.;
        r.saturation = 0.;
        r.exposure = Recipe::default().exposure;
        r.contrast = 0.;
        r.highlights = 0.;
        r.shadows = 0.;
        r.whites = 0.;
        r.blacks = 0.;
    }
    actions
}

/// What High Dynamic Range shows once the edit's HDR switch beside Treatment
/// is on: its HDR master where the viewport can show it (`shown`), else its SDR
/// rendition and why; an edit whose HDR master can't render yet says why
/// (`model::hdr::check_for`). Beside the edit, what the other side shows too
/// (`second`), so a comparison of brightness says when one side is SDR. With HDR
/// on, Lightroom's Preview for SDR display (`sdr_preview`, a view choice, not
/// saved) shows the SDR rendition instead, and Visualize HDR (`visualize_hdr`,
/// likewise) colors the photo by its stops above white.
#[allow(clippy::too_many_arguments)]
fn hdr_options(
    ui: &mut egui::Ui,
    r: &mut Recipe,
    sdr_preview: &mut bool,
    visualize_hdr: &mut bool,
    metadata: &crate::camera_data::Metadata,
    shown: &crate::app::develop::hdr_preview::Presentation,
    second: &[(&'static str, crate::app::develop::hdr_preview::Presentation)],
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
) {
    if r.hdr.is_active() {
        ui.add_space(space::XS);
        switch_row(
            ui,
            sdr_preview,
            "Preview for SDR display",
            "Show the SDR rendition, as SDR displays, the Library and SDR exports \
             show it, on this display too. Not saved with the edit.",
        );
        switch_row(
            ui,
            visualize_hdr,
            "Visualize HDR",
            "Color what lies above SDR white by its stops: green up to 1, blue-violet \
             up to 2, yellow up to 3, light blue beyond. The histogram marks its stops \
             the same way. Turns the clipping warning off, as J turns this off. \
             Not saved with the edit.",
        );
        let master_ok = crate::model::hdr::check_for(r, metadata);
        let text = match &master_ok {
            Err(e) => format!("Showing the SDR rendition. HDR export unavailable: {e}"),
            Ok(()) => presentation_note(shown),
        };
        hdr_note(ui, text);
        if r.hdr.sdr != crate::model::hdr::SdrRendition::default() {
            let effective_mode = if master_ok.is_ok() {
                sdr_rendition
            } else {
                crate::model::hdr::SdrRenditionMode::HdrOff
            };
            hdr_note(ui, sdr_settings_note(&r.hdr.sdr, effective_mode));
        }
    }
    second_side_note(ui, r.hdr.is_active(), second);
}

/// A caption followed by its switch, in `row`: at its start, or at its end when
/// `at_end`. Both are clickable. Returns whether it was clicked; the caller turns
/// it.
fn labelled_switch(
    ui: &mut egui::Ui,
    row: Rect,
    at_end: bool,
    on: bool,
    label: &str,
    tip: &str,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(crate::app::ui::design::text::SMALL),
        palette.tone(Tone::SOFT),
    );
    let width = galley.size().x + space::S + SWITCH.x;
    // At the end, the switch's track, narrower than its slot, ends where the
    // values and drop-downs above do.
    let left = if at_end {
        row.right() - width + SWITCH_TRACK_INSET
    } else {
        row.left()
    };
    let rect = Rect::from_min_size(Pos2::new(left, row.top()), Vec2::new(width, row.height()));
    let id = ui.id().with(("labelled-switch", label));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let ink = if !ui.is_enabled() {
        Tone::DISABLED
    } else if on || response.hovered() {
        Tone::BRIGHT
    } else {
        Tone::SOFT
    };
    ui.painter().galley_with_override_text_color(
        Pos2::new(rect.left(), rect.center().y - galley.size().y / 2.),
        galley,
        palette.tone(ink),
    );
    let slot = Rect::from_min_size(
        Pos2::new(rect.right() - SWITCH.x, rect.center().y - SWITCH.y / 2.),
        SWITCH,
    );
    let switch = crate::app::ui::widgets::switch_in(ui, slot, id.with("switch"), on, label);
    response.clicked() || switch.clicked()
}

/// What each side beside the edit shows (`second`), named, unless neither it nor
/// the edit (`edit_hdr`) is in HDR.
fn second_side_note(
    ui: &mut egui::Ui,
    edit_hdr: bool,
    second: &[(&'static str, crate::app::develop::hdr_preview::Presentation)],
) {
    use crate::app::develop::hdr_preview::Presentation;
    for (side, shown) in second {
        if edit_hdr || *shown != Presentation::Sdr(crate::app::develop::viewport::HDR_OFF) {
            hdr_note(ui, format!("{side}: {}", presentation_note(shown)));
        }
    }
}

/// What the SDR rendition makes of an HDR edit's SDR settings (`crs:SDR*`, from
/// Lightroom or Camera Raw), which Develop doesn't edit.
fn sdr_settings_note(
    sdr: &crate::model::hdr::SdrRendition,
    mode: crate::model::hdr::SdrRenditionMode,
) -> String {
    match sdr.unrendered_for(mode) {
        None => "The SDR rendition renders this edit's SDR settings, from Lightroom or \
                 Camera Raw."
            .to_owned(),
        Some(why) => format!(
            "This edit's SDR settings, from Lightroom or Camera Raw, are kept; the SDR \
             rendition renders none of them while one is beyond what renders: {why}."
        ),
    }
}

fn hdr_note(ui: &mut egui::Ui, note: String) {
    ui.add(egui::Label::new(egui::RichText::new(note).small()).wrap());
}

/// What `shown` says the viewport shows, as the note under the HDR switch.
fn presentation_note(shown: &crate::app::develop::hdr_preview::Presentation) -> String {
    use crate::app::develop::hdr_preview::Presentation;
    match shown {
        Presentation::Hdr { stops } => {
            format!("Showing HDR, up to {stops:.1} stops above white on this display")
        }
        Presentation::Rendering => "Showing the SDR rendition while HDR renders".to_owned(),
        Presentation::Failed(e) => format!("Showing the SDR rendition. HDR preview failed: {e}"),
        Presentation::Sdr(why) => format!("Showing the SDR rendition: {why}"),
        Presentation::Threshold {
            side: crate::rendered::ClipSide::Shadows,
            ..
        } => "Showing the master's crushed channels".to_owned(),
        Presentation::Threshold {
            visualize: false, ..
        } => "Showing the master's light above white: yellow where this display shows it, \
              red beyond"
            .to_owned(),
        Presentation::Threshold {
            visualize: true, ..
        } => "Showing the master's light above white by its stops".to_owned(),
    }
}

/// Width of the shared label column for Basic's inline Profile and WB rows.
const BASIC_LABEL_COLUMN: f32 = 44.;

/// A single-line row with a left label, a drop-down filling the middle, and a
/// trailing `size::MENU` (24×24 pt) square icon button so Profile and WB align
/// on the exact same vertical axes.
fn inline_control_row<R>(
    ui: &mut egui::Ui,
    label: &str,
    add: impl FnOnce(&mut egui::Ui, f32, f32) -> R,
) -> R {
    let side = size::MENU;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), side), Sense::hover());
    let ink = if ui.is_enabled() {
        Tone::SOFT
    } else {
        Tone::DISABLED
    };
    ui.painter().text(
        row.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(crate::app::ui::design::text::SMALL),
        theme::palette(ui.ctx()).tone(ink),
    );
    let controls = Rect::from_min_max(
        Pos2::new(row.left() + BASIC_LABEL_COLUMN + space::S, row.top()),
        row.max,
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(controls)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let menu_width = (ui.available_width() - side - space::XS).max(0.);
            add(ui, menu_width, side)
        },
    )
    .inner
}

/// Square action button beside a Basic inline drop-down (`Browse looks`,
/// `White balance selector`), `side` points across: the drop-down's height.
fn trailing_icon_button(
    ui: &mut egui::Ui,
    side: f32,
    icon: crate::app::ui::icons::Icon,
    label: &str,
    active: bool,
) -> egui::Response {
    use crate::app::ui::design::radius;
    use crate::app::ui::icons::paint_at;
    let palette = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let fill = if !enabled {
        Tone::CARD
    } else if active {
        Tone::PRESSED
    } else if hovered {
        Tone::RAISED
    } else {
        Tone::CARD
    };
    ui.painter()
        .rect_filled(rect, radius::CONTROL, palette.tone(fill));
    let tint = palette.tone(if !enabled {
        Tone::DISABLED
    } else if active {
        Tone::BRIGHT
    } else if hovered {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    });
    paint_at(ui.painter(), icon, rect.center(), 14., tint);
    let response = crate::app::ui::widgets::named(response, label);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The note says whether the SDR rendition renders the edit's SDR settings, and
    /// names the one that keeps it from rendering any.
    #[test]
    fn the_sdr_settings_note_says_what_renders() {
        use crate::model::hdr::SdrRenditionMode::{CameraRaw, HdrOff};
        let mut sdr = crate::model::hdr::SdrRendition {
            brightness: 0.3,
            ..Default::default()
        };
        assert!(sdr_settings_note(&sdr, HdrOff).starts_with("The SDR rendition renders"));
        assert!(sdr_settings_note(&sdr, CameraRaw).starts_with("The SDR rendition renders"));
        // Highlight Saturation (`SDRBlend`) is unrendered in HDR-off, but renders natively
        // under Camera Raw SDR rendition.
        sdr.blend = 0.4;
        assert!(
            sdr_settings_note(&sdr, HdrOff).ends_with("Highlight Saturation."),
            "{}",
            sdr_settings_note(&sdr, HdrOff)
        );
        assert!(
            sdr_settings_note(&sdr, CameraRaw).starts_with("The SDR rendition renders"),
            "{}",
            sdr_settings_note(&sdr, CameraRaw)
        );
        // Clarity remains unrendered under both modes.
        sdr.clarity = 0.2;
        assert!(
            sdr_settings_note(&sdr, HdrOff).ends_with("Clarity."),
            "{}",
            sdr_settings_note(&sdr, HdrOff)
        );
        assert!(
            sdr_settings_note(&sdr, CameraRaw).ends_with("Clarity."),
            "{}",
            sdr_settings_note(&sdr, CameraRaw)
        );
    }
    use crate::app::develop::hdr_preview::Presentation;

    /// The texts `second_side_note` draws for an edit in HDR or not (`edit_hdr`)
    /// beside a side showing `shown`.
    fn drawn(edit_hdr: bool, shown: Presentation) -> Vec<String> {
        let ctx = egui::Context::default();
        let side = [("Reference", shown)];
        let mut output = ctx.run_ui(Default::default(), |ui| {
            second_side_note(ui, edit_hdr, &side);
        });
        output.textures_delta.clear();
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    /// Beside an SDR edit, a reference in HDR still says what it shows and why, a
    /// failure included; one with HDR off says nothing, as neither side is HDR.
    #[test]
    fn the_side_beside_an_sdr_edit_says_what_it_shows() {
        let note = drawn(false, Presentation::Sdr("a visualization is shown"));
        assert_eq!(
            note,
            ["Reference: Showing the SDR rendition: a visualization is shown"]
        );
        let failed = drawn(false, Presentation::Failed("out of memory".into()));
        assert!(
            failed[0].contains("HDR preview failed: out of memory"),
            "{failed:?}"
        );
        let off = Presentation::Sdr(crate::app::develop::viewport::HDR_OFF);
        assert!(drawn(false, off.clone()).is_empty());
        assert_eq!(drawn(true, off).len(), 1, "beside an HDR edit");
    }
}

#[cfg(test)]
#[path = "basic_editor_tests.rs"]
mod editor_tests;
