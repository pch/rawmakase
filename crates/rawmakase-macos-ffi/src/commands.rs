//! Exhaustive command dispatch, generic parameter editing, and `AppCore::keymap`
//! keyboard shortcut routing for the native macOS frontend (`macos/`).
use crate::images::ThumbnailPixelStore;
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::develop::auto_kind::AutoKind;
use rawmakase_app::app::develop::controllers::DevelopPanel;
use rawmakase_app::app::develop::gestures::HoldKind;
use rawmakase_app::app::develop::ops::{Param, apply_param};
use rawmakase_app::app::library::descriptive::DescriptiveEdit;
use rawmakase_app::app::library::facets_data::Attribute;
use rawmakase_app::app::library::filter::{Label, toggle};
use rawmakase_app::app::library::folder_selection::Click as FolderClick;
use rawmakase_app::app::library::metadata::Edit as MetadataEdit;
use rawmakase_app::app::library::selection_core::Step as LibraryStep;
use rawmakase_app::app::library::sort::Sort;
use rawmakase_app::app::library::stacks_core::StackAction;
use rawmakase_app::app::library::textures::{PreviewSlot, SlotDemand};
use rawmakase_app::app::shell::commands::registry::bindings as b;
use rawmakase_app::app::shell::keymap::{KeyCode, Mods, Press};
use rawmakase_app::catalog::{CollectionId, PhotoId};
use rawmakase_app::edit_session::GestureId;
use rawmakase_app::edit_session::history::Step;
use rawmakase_app::model::color_grading::{
    Region as GradingRegion, hue_from_degrees, luminance_from_percent, saturation_from_percent,
};
use rawmakase_app::model::effects::VignetteStyle;
use rawmakase_app::model::negative::FilmType;
use rawmakase_app::model::panels::{Panel, PanelState};
use rawmakase_app::model::params::ParameterId;
use rawmakase_app::model::point_color::{MAX_SWATCHES, PointColor};
use rawmakase_app::model::recipe::{Recipe, Treatment};
use rawmakase_app::model::transform::UprightMode;
use rawmakase_app::session::{DevelopTab, Module, PanelChange, WorkspacePanel};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

/// Resolves any Develop parameter name: all 60 [`ParameterId`] names (plus
/// `temp` / `angle` aliases) as well as Color Mixer / B&W Mix specs
/// (`band1.hue`, `band1.sat`, `band1.lum`, `band1.gray`).
pub(crate) fn parse_param_name(name: &str) -> Option<Param> {
    if let Some(p) = Param::parse(name) {
        return Some(p);
    }
    let lowered = name.to_ascii_lowercase();
    ParameterId::ALL
        .into_iter()
        .find(|id| id.name() == lowered)
        .map(Param::Setting)
}

/// Applies a named Develop parameter (either discrete step or pointer gesture)
/// through the single authoritative [`apply_param`] core helper.
pub(crate) fn apply_named_param(
    core: &mut AppCore,
    active_gestures: &mut HashMap<u64, GestureId>,
    name: &str,
    value: f32,
    gesture_slot: Option<u64>,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    let Some(param) = parse_param_name(name) else {
        return false;
    };
    let meta = core.document.metadata.clone();
    let mut draft = core.document.edit.recipe().clone();
    let Ok(step) = apply_param(&mut draft, param, Some(value), 0, None, 0, meta.as_ref()) else {
        return false;
    };

    let changed = if let Some(slot) = gesture_slot {
        let gid = *active_gestures.entry(slot).or_insert_with(GestureId::next);
        let (changed, _) =
            core.edit_gesture_core(gid, HoldKind::Pointer, step, |r| *r = draft.clone());
        changed
    } else {
        let (changed, _) = core.change_edit_core(step, |r| *r = draft.clone());
        if changed {
            core.sync_undo_core();
        }
        changed
    };
    if changed && core.document.full().is_some() {
        core.schedule_headless(true);
    }
    changed
}

/// Resets a single named Develop parameter to its default value as one History step.
fn reset_named_param(core: &mut AppCore, name: &str) -> bool {
    let Some(param) = parse_param_name(name) else {
        return false;
    };
    let meta = core.document.metadata.clone();
    let resolved = match param {
        Param::Setting(id) => Param::Setting(id.for_photo(meta.as_ref())),
        other => other,
    };
    let mut default_recipe = core
        .photo_defaults_core()
        .map(|d| d.recipe)
        .unwrap_or_default();
    let default_val = resolved.shown(&mut default_recipe, 0) as f32;
    let mut dummy = HashMap::new();
    apply_named_param(core, &mut dummy, name, default_val, None)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum MacosCommand {
    // --- Library sidebar & sources ---
    SelectAllPhotographs,
    SelectQuickCollection,
    SelectPreviousImport,
    SelectFolder {
        key: String,
        #[serde(default)]
        toggle: bool,
        #[serde(default)]
        range: bool,
        #[serde(default)]
        rows: Vec<String>,
    },
    ToggleFolderExpanded {
        key: String,
    },
    SelectCollection {
        id: i64,
    },
    CreateCollection {
        name: String,
        #[serde(default)]
        parent_id: Option<i64>,
        #[serde(default)]
        is_set: bool,
    },
    DeleteCollection {
        id: i64,
    },
    // --- Library view & selection ---
    SetLibraryView {
        view: String,
    },
    CycleGridCellStyle,
    CompareStepCandidate {
        delta: i32,
    },
    CompareSwap,
    CompareMakeSelect,
    CompareSetActive {
        candidate: bool,
    },
    ClickPhoto {
        photo_id: i64,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        command: bool,
    },
    SelectAll,
    SelectNone,
    SelectFlagged,
    StepPhoto {
        delta: isize,
        #[serde(default)]
        extend: bool,
    },
    // --- Library filter bar & sort ---
    SetFilterFlag {
        flag: Option<i32>,
    },
    SetFilterMinRating {
        rating: Option<i32>,
    },
    ToggleFilterLabel {
        label: String,
    },
    SetFilterQuery {
        query: String,
    },
    SetFilterEnabled {
        enabled: bool,
    },
    ClearFilters,
    SetSort {
        sort: String,
        #[serde(default)]
        reverse: Option<bool>,
    },
    ToggleMetadataFacet {
        attribute: String,
        value: Option<String>,
    },
    // --- Library photo mutations ---
    SetRating {
        rating: i32,
        #[serde(default)]
        advance: bool,
    },
    SetFlag {
        flag: i32,
        #[serde(default)]
        advance: bool,
    },
    SetColorLabel {
        label: String,
        #[serde(default)]
        toggle: bool,
        #[serde(default)]
        advance: bool,
    },
    StackAction {
        action: String,
    },
    EditPhotoMetadata {
        photo_id: i64,
        #[serde(default)]
        copy_name: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        caption: Option<String>,
    },
    RevealInFinder {
        photo_id: i64,
    },
    RemoveFromCatalog {
        photo_ids: Vec<i64>,
    },
    // --- Develop Basic / Treatment / Profile / WB / Auto / HDR ---
    SetTreatment {
        treatment: String,
    },
    ToggleTreatment,
    AutoBlackWhiteMix,
    SetProfile {
        index: Option<usize>,
    },
    SetProfileAmount {
        value: f32,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    SetWhiteBalancePreset {
        preset: String,
    },
    AutoTone,
    AutoWhiteBalance,
    AutoNegative,
    SetHdrEnabled {
        enabled: bool,
    },
    SetHdrLimit {
        limit: f32,
    },
    SetSdrPreview {
        enabled: bool,
    },
    // --- Develop Panel switches & resets ---
    SetPanelEnabled {
        panel: String,
        enabled: bool,
    },
    ResetPanel {
        panel: String,
    },
    ResetAll,
    ResetParam {
        name: String,
    },
    // --- Tone Curve ---
    SetToneCurvePoints {
        channel: String,
        points: Vec<[f32; 2]>,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    // --- Point Color ---
    AddPointColorSwatch {
        #[serde(default)]
        hue_sixth: Option<f32>,
    },
    UpdatePointColorSwatch {
        index: usize,
        #[serde(default)]
        shift: Option<[f32; 3]>,
        #[serde(default)]
        range: Option<f32>,
        #[serde(default)]
        variance: Option<f32>,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    DeletePointColorSwatch {
        index: usize,
    },
    SetPointColorVisualize {
        index: Option<usize>,
    },
    // --- Color Grading ---
    SetColorGrading {
        region: String,
        hue_deg: f32,
        sat_pct: f32,
        lum_pct: f32,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    // --- Detail / Lens / Transform / Effects / Negative ---
    SetAiDenoiseEnabled {
        enabled: bool,
    },
    SetLensToggle {
        field: String,
        enabled: bool,
    },
    SetDefringe {
        purple: f32,
        green: f32,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    SetUprightMode {
        mode: String,
    },
    SetConstrainCrop {
        enabled: bool,
    },
    SetVignetteStyle {
        style: String,
    },
    SetVignetteExtra {
        #[serde(default)]
        roundness: Option<f32>,
        #[serde(default)]
        highlights: Option<f32>,
        #[serde(default)]
        gesture_id: Option<u64>,
    },
    SetNegativeEnabled {
        enabled: bool,
        #[serde(default)]
        film: Option<String>,
    },
    // --- Presets, Looks, History, Snapshots ---
    ApplyPreset {
        id: String,
    },
    TogglePresetFavorite {
        id: String,
    },
    SetPresetFilter {
        query: String,
    },
    SetLookFilter {
        query: String,
    },
    JumpHistory {
        index: usize,
    },
    CreateSnapshot {
        #[serde(default)]
        name: Option<String>,
    },
    ApplySnapshot {
        id: i64,
    },
    RenameSnapshot {
        id: i64,
        name: String,
    },
    DeleteSnapshot {
        id: i64,
    },
    // --- Zoom, Pan, Scopes, Panels, Key Dispatch ---
    SetZoom {
        level: f32,
    },
    ToggleZoom {
        #[serde(default)]
        x: Option<f32>,
        #[serde(default)]
        y: Option<f32>,
    },
    StepZoom {
        up: bool,
    },
    PanZoom {
        dx_px: f32,
        dy_px: f32,
    },
    SetVectorscopeShown {
        shown: bool,
    },
    SetCurveHistogramShown {
        shown: bool,
    },
    SetPresetThumbnailsShown {
        shown: bool,
    },
    SetLookThumbnailsShown {
        shown: bool,
    },
    ChangePanels {
        change: String,
    },
    SetDevelopTab {
        tab: String,
    },
    SetAutoAdvance {
        enabled: bool,
    },
    ToggleAutoSync,
    ToggleClipping,
    ToggleBefore,
    CopySettings,
    PasteSettings,
    PastePrevious,
    DispatchKey {
        key: String,
        #[serde(default)]
        physical: Option<String>,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        command: bool,
        #[serde(default)]
        option: bool,
        #[serde(default)]
        control: bool,
        #[serde(default)]
        is_repeat: bool,
        #[serde(default)]
        text_focused: bool,
    },
}

fn parse_panel_switch(name: &str) -> Option<Panel> {
    match name.to_ascii_lowercase().as_str() {
        "tone_curve" => Some(Panel::ToneCurve),
        "color_mixer" | "point_color" => Some(Panel::ColorMixer),
        "black_white_mix" | "bw_mix" => Some(Panel::BlackWhiteMix),
        "color_grading" => Some(Panel::ColorGrading),
        "detail" => Some(Panel::Detail),
        "lens_corrections" | "lens" => Some(Panel::LensCorrections),
        "transform" => Some(Panel::Transform),
        "effects" => Some(Panel::Effects),
        "calibration" => Some(Panel::Calibration),
        "spot_removal" => Some(Panel::SpotRemoval),
        "red_eye" => Some(Panel::RedEye),
        "masks" => Some(Panel::Masks),
        _ => None,
    }
}

fn parse_develop_panel(name: &str) -> Option<DevelopPanel> {
    match name.to_ascii_lowercase().as_str() {
        "basic" => Some(DevelopPanel::Basic),
        "tone_curve" => Some(DevelopPanel::ToneCurve),
        "color_mixer" => Some(DevelopPanel::ColorMixer),
        "black_white_mix" | "bw_mix" => Some(DevelopPanel::BlackWhiteMix),
        "point_color" => Some(DevelopPanel::PointColor),
        "color_grading" => Some(DevelopPanel::ColorGrading),
        "detail" => Some(DevelopPanel::Detail),
        "lens_corrections" | "lens" => Some(DevelopPanel::LensCorrections),
        "transform" => Some(DevelopPanel::Transform),
        "effects" => Some(DevelopPanel::Effects),
        "calibration" => Some(DevelopPanel::Calibration),
        "negative" => Some(DevelopPanel::Negative),
        _ => None,
    }
}

fn parse_label(name: &str) -> Option<Label> {
    match name.to_ascii_lowercase().as_str() {
        "red" => Some(Label::Color("Red".to_string())),
        "yellow" => Some(Label::Color("Yellow".to_string())),
        "green" => Some(Label::Color("Green".to_string())),
        "blue" => Some(Label::Color("Blue".to_string())),
        "purple" => Some(Label::Color("Purple".to_string())),
        "none" | "" => Some(Label::None),
        "other" => Some(Label::Other),
        _ => None,
    }
}

fn parse_sort(name: &str) -> Option<Sort> {
    match name.to_ascii_lowercase().as_str() {
        "capture_time" => Some(Sort::CaptureTime),
        "filename" | "file_name" => Some(Sort::FileName),
        "rating" => Some(Sort::Rating),
        "flag" | "pick" => Some(Sort::Pick),
        "label" | "color_label" => Some(Sort::LabelColor),
        "label_text" => Some(Sort::LabelText),
        "edit_time" => Some(Sort::EditTime),
        "added" | "added_order" => Some(Sort::AddedOrder),
        "extension" => Some(Sort::Extension),
        "aspect_ratio" => Some(Sort::AspectRatio),
        "custom" => Some(Sort::Custom),
        _ => None,
    }
}

fn parse_attribute(name: &str) -> Option<Attribute> {
    match name.to_ascii_lowercase().as_str() {
        "camera" => Some(Attribute::Camera),
        "lens" => Some(Attribute::Lens),
        "iso" => Some(Attribute::Iso),
        "focal_length" => Some(Attribute::FocalLength),
        "aperture" => Some(Attribute::Aperture),
        "shutter" | "shutter_speed" => Some(Attribute::ShutterSpeed),
        "file_type" => Some(Attribute::FileType),
        "keyword" => Some(Attribute::Keyword),
        _ => None,
    }
}

fn parse_grading_region(name: &str) -> Option<GradingRegion> {
    match name.to_ascii_lowercase().as_str() {
        "shadows" => Some(GradingRegion::Shadows),
        "midtones" => Some(GradingRegion::Midtones),
        "highlights" => Some(GradingRegion::Highlights),
        "global" => Some(GradingRegion::Global),
        _ => None,
    }
}

fn parse_upright_mode(name: &str) -> Option<UprightMode> {
    match name.to_ascii_lowercase().as_str() {
        "off" => Some(UprightMode::Off),
        "auto" => Some(UprightMode::Auto),
        "full" => Some(UprightMode::Full),
        "level" => Some(UprightMode::Level),
        "vertical" => Some(UprightMode::Vertical),
        "guided" => Some(UprightMode::Guided),
        _ => None,
    }
}

fn parse_key_code(name: &str) -> Option<KeyCode> {
    let trimmed = name.trim();
    if trimmed.len() == 1 {
        let ch = trimmed.chars().next()?;
        return match ch.to_ascii_uppercase() {
            'A' => Some(KeyCode::A),
            'B' => Some(KeyCode::B),
            'C' => Some(KeyCode::C),
            'D' => Some(KeyCode::D),
            'E' => Some(KeyCode::E),
            'F' => Some(KeyCode::F),
            'G' => Some(KeyCode::G),
            'H' => Some(KeyCode::H),
            'I' => Some(KeyCode::I),
            'J' => Some(KeyCode::J),
            'K' => Some(KeyCode::K),
            'L' => Some(KeyCode::L),
            'M' => Some(KeyCode::M),
            'N' => Some(KeyCode::N),
            'O' => Some(KeyCode::O),
            'P' => Some(KeyCode::P),
            'Q' => Some(KeyCode::Q),
            'R' => Some(KeyCode::R),
            'S' => Some(KeyCode::S),
            'T' => Some(KeyCode::T),
            'U' => Some(KeyCode::U),
            'V' => Some(KeyCode::V),
            'W' => Some(KeyCode::W),
            'X' => Some(KeyCode::X),
            'Y' => Some(KeyCode::Y),
            'Z' => Some(KeyCode::Z),
            '0' => Some(KeyCode::Num0),
            '1' => Some(KeyCode::Num1),
            '2' => Some(KeyCode::Num2),
            '3' => Some(KeyCode::Num3),
            '4' => Some(KeyCode::Num4),
            '5' => Some(KeyCode::Num5),
            '6' => Some(KeyCode::Num6),
            '7' => Some(KeyCode::Num7),
            '8' => Some(KeyCode::Num8),
            '9' => Some(KeyCode::Num9),
            '-' => Some(KeyCode::Minus),
            '=' => Some(KeyCode::Equals),
            '+' => Some(KeyCode::Plus),
            '[' => Some(KeyCode::OpenBracket),
            ']' => Some(KeyCode::CloseBracket),
            '\\' => Some(KeyCode::Backslash),
            '/' => Some(KeyCode::Slash),
            ',' => Some(KeyCode::Comma),
            '.' => Some(KeyCode::Period),
            ' ' => Some(KeyCode::Space),
            _ => None,
        };
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "tab" => Some(KeyCode::Tab),
        "return" | "enter" => Some(KeyCode::Enter),
        "escape" | "esc" => Some(KeyCode::Escape),
        "space" => Some(KeyCode::Space),
        "backspace" => Some(KeyCode::Backspace),
        "delete" => Some(KeyCode::Delete),
        "left" | "arrowleft" => Some(KeyCode::ArrowLeft),
        "right" | "arrowright" => Some(KeyCode::ArrowRight),
        "up" | "arrowup" => Some(KeyCode::ArrowUp),
        "down" | "arrowdown" => Some(KeyCode::ArrowDown),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pageup" | "page_up" => Some(KeyCode::PageUp),
        "pagedown" | "page_down" => Some(KeyCode::PageDown),
        "f1" => Some(KeyCode::F1),
        "f2" => Some(KeyCode::F2),
        "f3" => Some(KeyCode::F3),
        "f4" => Some(KeyCode::F4),
        "f5" => Some(KeyCode::F5),
        "f6" => Some(KeyCode::F6),
        "f7" => Some(KeyCode::F7),
        "f8" => Some(KeyCode::F8),
        "f9" => Some(KeyCode::F9),
        "f10" => Some(KeyCode::F10),
        "f11" => Some(KeyCode::F11),
        "f12" => Some(KeyCode::F12),
        _ => None,
    }
}

fn edit_recipe_step(
    core: &mut AppCore,
    active_gestures: &mut HashMap<u64, GestureId>,
    gesture_slot: Option<u64>,
    step: Step,
    f: impl FnOnce(&mut Recipe),
) -> bool {
    let changed = if let Some(slot) = gesture_slot {
        let gid = *active_gestures.entry(slot).or_insert_with(GestureId::next);
        let (changed, _) = core.edit_gesture_core(gid, HoldKind::Pointer, Some(step), f);
        changed
    } else {
        let (changed, _) = core.change_edit_core(Some(step), f);
        if changed {
            core.sync_undo_core();
        }
        changed
    };
    if changed && core.document.full().is_some() {
        core.schedule_headless(true);
    }
    changed
}

fn ensure_loupe_photo_loaded(core: &mut AppCore) {
    let Some((id, path)) = core.library.as_ref().and_then(|lib| {
        if !lib.loupe_open() {
            return None;
        }
        let id = lib.selected()?;
        let photo = lib.photo(id)?;
        Some((id, photo.path.clone()))
    }) else {
        return;
    };
    if core.document.catalog_photo != Some(id)
        || core.document.full().is_none() && !core.document.loading()
    {
        let _ = core.load_raw_headless(path, Some(id));
    }
}

/// Dispatches an exhaustive [`MacosCommand`] against `AppCore` and returns
/// `Ok(true)` if handled/applied or `Ok(false)` if it was a valid no-op.
pub(crate) fn dispatch_command(
    core: &mut AppCore,
    thumbs: &mut ThumbnailPixelStore,
    active_gestures: &mut HashMap<u64, GestureId>,
    cmd: MacosCommand,
) -> Result<bool, String> {
    match cmd {
        MacosCommand::SelectAllPhotographs => {
            if let Some(lib) = &mut core.library {
                lib.select_all_photographs();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectQuickCollection => {
            if let Some(lib) = &mut core.library {
                lib.select_quick_collection();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectPreviousImport => {
            if let Some(lib) = &mut core.library {
                lib.show_previous_import();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectFolder {
            key,
            toggle,
            range,
            rows,
        } => {
            if let Some(lib) = &mut core.library {
                let click = if range {
                    FolderClick::Range
                } else if toggle {
                    FolderClick::Toggle
                } else {
                    FolderClick::Replace
                };
                let row_refs: Vec<&str> = rows.iter().map(String::as_str).collect();
                lib.click_folder(&key, click, &row_refs);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::ToggleFolderExpanded { key } => {
            if let Some(lib) = &mut core.library {
                if !lib.expanded.remove(&key) {
                    lib.expanded.insert(key);
                }
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectCollection { id } => {
            if let Some(lib) = &mut core.library {
                lib.select_collection(CollectionId(id));
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CreateCollection {
            name,
            parent_id,
            is_set,
        } => {
            if let Some(lib) = &mut core.library {
                let parent = parent_id.map(CollectionId);
                match lib.create_collection(is_set, &name, parent, &[], false) {
                    Ok(_) => {
                        core.sync_undo_core();
                        return Ok(true);
                    }
                    Err(e) => {
                        let msg = format!("Collection not created: {e:#}");
                        core.messages.fail(&msg);
                        return Err(msg);
                    }
                }
            }
            Ok(false)
        }
        MacosCommand::DeleteCollection { id } => {
            if let Some(lib) = &mut core.library {
                match lib.delete_collection(CollectionId(id)) {
                    Ok(_) => {
                        core.sync_undo_core();
                        return Ok(true);
                    }
                    Err(e) => {
                        let msg = format!("Collection not deleted: {e:#}");
                        core.messages.fail(&msg);
                        return Err(msg);
                    }
                }
            }
            Ok(false)
        }
        MacosCommand::SetLibraryView { view } => {
            if let Some(lib) = &mut core.library {
                match view.to_ascii_lowercase().as_str() {
                    "grid" => {
                        lib.show_grid_view();
                        thumbs.clear_all_screen_slots(lib);
                    }
                    "loupe" => {
                        lib.open_loupe_view();
                        thumbs.clear_all_screen_slots(lib);
                    }
                    "compare" => {
                        lib.open_compare_view();
                        lib.clear_screen_slot(
                            rawmakase_app::app::library::screen::ScreenSlot::Survey,
                        );
                    }
                    "survey" => {
                        lib.open_survey_view();
                        lib.clear_screen_slot(
                            rawmakase_app::app::library::screen::ScreenSlot::Compare,
                        );
                    }
                    _ => return Err(format!("Unknown library view: {view}")),
                }
                ensure_loupe_photo_loaded(core);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CycleGridCellStyle => {
            if let Some(lib) = &mut core.library {
                lib.cycle_cell_style();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CompareStepCandidate { delta } => {
            if let Some(lib) = &mut core.library {
                lib.compare_step_candidate(delta);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CompareSwap => {
            if let Some(lib) = &mut core.library {
                lib.compare_swap();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CompareMakeSelect => {
            if let Some(lib) = &mut core.library {
                lib.compare_make_select();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::CompareSetActive { candidate } => {
            if let Some(lib) = &mut core.library {
                lib.compare_active_candidate = candidate;
                let id = if candidate {
                    lib.compare_candidate
                } else {
                    lib.compare_select
                };
                if let Some(id) = id {
                    lib.make_active(id);
                }
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::ClickPhoto {
            photo_id,
            shift,
            command,
        } => {
            if let Some(lib) = &mut core.library {
                lib.click_mods(PhotoId(photo_id), shift, command);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectAll => {
            if let Some(lib) = &mut core.library {
                lib.select_all();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectNone => {
            if let Some(lib) = &mut core.library {
                lib.select(None);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SelectFlagged => {
            if let Some(lib) = &mut core.library {
                lib.select_flagged();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::StepPhoto { delta, extend } => {
            if let Some(lib) = &mut core.library {
                lib.step(LibraryStep::By(delta), extend);
                if core.module == Module::Develop
                    && let Some(id) = lib.selected()
                {
                    let _ = core.open_catalog_photo_headless(id);
                }
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetFilterFlag { flag } => {
            if let Some(lib) = &mut core.library {
                lib.filters.flags.clear();
                if let Some(f) = flag {
                    lib.filters.flags.insert(f.clamp(-1, 1));
                }
                lib.filters.enabled = true;
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetFilterMinRating { rating } => {
            if let Some(lib) = &mut core.library {
                lib.filters.rating = rating.map(|r| r.clamp(0, 5));
                lib.filters.enabled = true;
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::ToggleFilterLabel { label } => {
            let Some(lbl) = parse_label(&label) else {
                return Err(format!("Unknown color label: {label}"));
            };
            if let Some(lib) = &mut core.library {
                toggle(&mut lib.filters.labels, lbl);
                lib.filters.enabled = true;
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetFilterQuery { query } => {
            if let Some(lib) = &mut core.library {
                lib.set_search_query(query);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetFilterEnabled { enabled } => {
            if let Some(lib) = &mut core.library {
                lib.filters.enabled = enabled;
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::ClearFilters => {
            if let Some(lib) = &mut core.library {
                lib.filters.clear_bar();
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetSort { sort, reverse } => {
            let Some(s) = parse_sort(&sort) else {
                return Err(format!("Unknown sort: {sort}"));
            };
            if let Some(lib) = &mut core.library {
                lib.filters.sort = s;
                if let Some(rev) = reverse {
                    lib.filters.reverse = rev;
                }
                lib.sort_chosen();
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::ToggleMetadataFacet { attribute, value } => {
            let Some(attr) = parse_attribute(&attribute) else {
                return Err(format!("Unknown metadata attribute: {attribute}"));
            };
            if let Some(lib) = &mut core.library {
                let entry = lib.filters.metadata.entry(attr).or_default();
                toggle(entry, value);
                if entry.is_empty() {
                    lib.filters.metadata.remove(&attr);
                }
                lib.filters.enabled = true;
                lib.filter();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::SetRating { rating, advance } => {
            let edit = MetadataEdit::Rating(rating.clamp(0, 5));
            Ok(apply_metadata_edit(core, edit, advance))
        }
        MacosCommand::SetFlag { flag, advance } => {
            let edit = MetadataEdit::Flag(flag.clamp(-1, 1));
            Ok(apply_metadata_edit(core, edit, advance))
        }
        MacosCommand::SetColorLabel {
            label,
            toggle: is_toggle,
            advance,
        } => {
            let normalized = match label.to_ascii_lowercase().as_str() {
                "red" => "Red",
                "yellow" => "Yellow",
                "green" => "Green",
                "blue" => "Blue",
                "purple" => "Purple",
                _ => "",
            };
            let edit = if is_toggle && !normalized.is_empty() {
                MetadataEdit::ToggleLabel(normalized.to_string())
            } else {
                MetadataEdit::Label(normalized.to_string())
            };
            Ok(apply_metadata_edit(core, edit, advance))
        }
        MacosCommand::StackAction { action } => {
            let stack_action = match action.to_ascii_lowercase().as_str() {
                "group" => StackAction::Group,
                "unstack" => StackAction::Unstack,
                "toggle" => StackAction::Toggle,
                "to_top" => StackAction::MoveToTop,
                _ => return Err(format!("Unknown stack action: {action}")),
            };
            if let Some(lib) = &mut core.library {
                let ids = lib.selected_ids();
                lib.stack_action(stack_action, ids);
                core.sync_undo_core();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::EditPhotoMetadata {
            photo_id,
            copy_name,
            title,
            caption,
        } => {
            if let Some(lib) = &mut core.library {
                let id = PhotoId(photo_id);
                if let Some(cn) = copy_name {
                    if let Err(e) = lib.session.rename_copy(id, &cn) {
                        let msg = format!("Copy name not saved: {e:#}");
                        core.messages.fail(&msg);
                        return Err(msg);
                    }
                    lib.reloaded();
                }
                if let Some(t) = title
                    && let Err(e) = lib.edit_descriptive(
                        &[id],
                        DescriptiveEdit::Text(rawmakase_app::metadata::TextField::Title, t),
                    )
                {
                    let msg = format!("Title not saved: {e:#}");
                    core.messages.fail(&msg);
                    return Err(msg);
                }
                if let Some(c) = caption
                    && let Err(e) = lib.edit_descriptive(
                        &[id],
                        DescriptiveEdit::Text(rawmakase_app::metadata::TextField::Caption, c),
                    )
                {
                    let msg = format!("Caption not saved: {e:#}");
                    core.messages.fail(&msg);
                    return Err(msg);
                }
                core.sync_undo_core();
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::RevealInFinder { photo_id } => {
            if let Some(path) = core
                .library
                .as_ref()
                .and_then(|l| l.photo(PhotoId(photo_id)))
                .map(|p| p.path.clone())
            {
                let _ = rawmakase_app::platform::reveal::reveal(&path);
                return Ok(true);
            }
            Ok(false)
        }
        MacosCommand::RemoveFromCatalog { photo_ids } => {
            let ids: Vec<PhotoId> = photo_ids.into_iter().map(PhotoId).collect();
            if ids.is_empty() {
                return Ok(false);
            }
            let removed = core.remove_photos_from_catalog_headless(ids)?;
            if let Some(lib) = &mut core.library {
                let _ = thumbs.sync_from_library(lib);
            }
            Ok(removed > 0)
        }
        MacosCommand::SetTreatment { treatment } => {
            let t = match treatment.to_ascii_lowercase().as_str() {
                "black_white" | "bw" => Treatment::BlackWhite,
                _ => Treatment::Color,
            };
            Ok(core.set_treatment_headless(t))
        }
        MacosCommand::ToggleTreatment => Ok(core.toggle_treatment_headless()),
        MacosCommand::AutoBlackWhiteMix => Ok(core.auto_black_white_mix_headless()),
        MacosCommand::SetProfile { index } => Ok(core.set_profile_headless(index)),
        MacosCommand::SetProfileAmount { value, gesture_id } => {
            let clamped = (value / 100.0).clamp(0.0, 2.0);
            Ok(edit_recipe_step(
                core,
                active_gestures,
                gesture_id,
                Step::new("Profile Amount", format!("{:.0}", clamped * 100.0)),
                |r| r.profile_amount = clamped,
            ))
        }
        MacosCommand::SetWhiteBalancePreset { preset } => {
            Ok(core.set_white_balance_preset_headless(&preset))
        }
        MacosCommand::AutoTone => {
            core.start_auto_core(AutoKind::Settings);
            Ok(true)
        }
        MacosCommand::AutoWhiteBalance => {
            core.start_auto_core(AutoKind::WhiteBalance);
            Ok(true)
        }
        MacosCommand::AutoNegative => {
            core.start_auto_core(AutoKind::Negative);
            Ok(true)
        }
        MacosCommand::SetHdrEnabled { enabled } => Ok(edit_recipe_step(
            core,
            active_gestures,
            None,
            Step::new("HDR", if enabled { "On" } else { "Off" }),
            |r| r.hdr.enabled = enabled,
        )),
        MacosCommand::SetHdrLimit { limit } => {
            let clamped = limit.clamp(
                *rawmakase_app::model::hdr::LIMIT_RANGE.start(),
                *rawmakase_app::model::hdr::LIMIT_RANGE.end(),
            );
            Ok(edit_recipe_step(
                core,
                active_gestures,
                None,
                Step::new("HDR Limit", format!("{clamped:.1} stops")),
                |r| r.hdr.limit = clamped,
            ))
        }
        MacosCommand::SetSdrPreview { enabled } => {
            if core.preview.sdr_preview != enabled {
                core.preview.sdr_preview = enabled;
                if core.is_loupe_viewport_active() && core.document.full().is_some() {
                    core.schedule_headless(false);
                }
                Ok(true)
            } else {
                Ok(false)
            }
        }
        MacosCommand::SetPanelEnabled { panel, enabled } => {
            let Some(p) = parse_panel_switch(&panel) else {
                return Err(format!("Unknown panel switch: {panel}"));
            };
            Ok(core.set_panel_enabled_headless(p, enabled))
        }
        MacosCommand::ResetPanel { panel } => {
            let Some(p) = parse_develop_panel(&panel) else {
                return Err(format!("Unknown panel: {panel}"));
            };
            Ok(core.reset_panel_headless(p))
        }
        MacosCommand::ResetAll => Ok(core.reset_all_headless()),
        MacosCommand::ResetParam { name } => Ok(reset_named_param(core, &name)),
        MacosCommand::SetToneCurvePoints {
            channel,
            mut points,
            gesture_id,
        } => {
            for pt in &mut points {
                pt[0] = pt[0].clamp(0.0, 1.0);
                pt[1] = pt[1].clamp(0.0, 1.0);
            }
            points.sort_by(|a, b| a[0].total_cmp(&b[0]));
            // Ensure strictly increasing X spacing and at least 2 points.
            let mut clean: Vec<[f32; 2]> = Vec::with_capacity(points.len().max(2));
            for pt in points {
                if let Some(last) = clean.last_mut()
                    && (pt[0] - last[0]).abs() < 1e-3
                {
                    *last = pt;
                    continue;
                }
                clean.push(pt);
            }
            if clean.len() < 2 {
                clean = vec![[0.0, 0.0], [1.0, 1.0]];
            }
            let ch_idx = match channel.to_ascii_lowercase().as_str() {
                "rgb" | "master" => None,
                "red" | "r" => Some(0usize),
                "green" | "g" => Some(1usize),
                "blue" | "b" => Some(2usize),
                _ => return Err(format!("Unknown curve channel: {channel}")),
            };
            let step_name = match ch_idx {
                None => "Tone Curve",
                Some(0) => "Red Curve",
                Some(1) => "Green Curve",
                Some(2) => "Blue Curve",
                _ => "Tone Curve",
            };
            Ok(edit_recipe_step(
                core,
                active_gestures,
                gesture_id,
                Step::new(step_name, ""),
                |r| {
                    match ch_idx {
                        None => r.curve.points = clean,
                        Some(c) => r.effects.channels[c].points = clean,
                    }
                    r.panels.set(Panel::ToneCurve, PanelState::On);
                },
            ))
        }
        MacosCommand::AddPointColorSwatch { hue_sixth } => {
            if core.document.edit.recipe().point_colors.len() >= MAX_SWATCHES {
                return Ok(false);
            }
            let h = hue_sixth.unwrap_or(0.0).rem_euclid(6.0);
            let swatch = PointColor::sampled([h, 0.65, 0.5]);
            Ok(edit_recipe_step(
                core,
                active_gestures,
                None,
                Step::new("Point Color", "Add Swatch"),
                |r| {
                    r.point_colors.push(swatch);
                    r.panels.set(Panel::ColorMixer, PanelState::On);
                },
            ))
        }
        MacosCommand::UpdatePointColorSwatch {
            index,
            shift,
            range,
            variance,
            gesture_id,
        } => {
            if index >= core.document.edit.recipe().point_colors.len() {
                return Ok(false);
            }
            Ok(edit_recipe_step(
                core,
                active_gestures,
                gesture_id,
                Step::new("Point Color", format!("Swatch {}", index + 1)),
                |r| {
                    if let Some(s) = r.point_colors.get_mut(index) {
                        if let Some(sh) = shift {
                            s.shift = [
                                (sh[0] / 100.0).clamp(-1.0, 1.0),
                                (sh[1] / 100.0).clamp(-1.0, 1.0),
                                (sh[2] / 100.0).clamp(-1.0, 1.0),
                            ];
                        }
                        if let Some(rng) = range {
                            s.range = (rng / 100.0).clamp(0.0, 1.0);
                        }
                        if let Some(var) = variance {
                            s.variance = (var / 100.0).clamp(-1.0, 1.0);
                        }
                        r.panels.set(Panel::ColorMixer, PanelState::On);
                    }
                },
            ))
        }
        MacosCommand::DeletePointColorSwatch { index } => {
            if index >= core.document.edit.recipe().point_colors.len() {
                return Ok(false);
            }
            Ok(edit_recipe_step(
                core,
                active_gestures,
                None,
                Step::new("Point Color", "Remove Swatch"),
                |r| {
                    if index < r.point_colors.len() {
                        r.point_colors.remove(index);
                    }
                },
            ))
        }
        MacosCommand::SetPointColorVisualize { index } => {
            core.set_visualized_point_color_headless(index);
            Ok(true)
        }
        MacosCommand::SetColorGrading {
            region,
            hue_deg,
            sat_pct,
            lum_pct,
            gesture_id,
        } => {
            let Some(reg) = parse_grading_region(&region) else {
                return Err(format!("Unknown grading region: {region}"));
            };
            let hue = hue_from_degrees(hue_deg).unwrap_or(0.0);
            let sat = saturation_from_percent(sat_pct).unwrap_or(0.0);
            let lum = luminance_from_percent(lum_pct).unwrap_or(0.0);
            Ok(edit_recipe_step(
                core,
                active_gestures,
                gesture_id,
                Step::new(
                    format!("Color Grading {}", reg.title()),
                    format!("{hue_deg:.0}° / {sat_pct:.0}%"),
                ),
                |r| {
                    *reg.grade_mut(r) = [hue, sat, lum];
                    r.panels.set(Panel::ColorGrading, PanelState::On);
                },
            ))
        }
        MacosCommand::SetAiDenoiseEnabled { enabled } => Ok(edit_recipe_step(
            core,
            active_gestures,
            None,
            Step::new("AI Denoise", if enabled { "On" } else { "Off" }),
            |r| {
                r.ai_denoise.enabled = enabled;
                if enabled {
                    r.panels.set(Panel::Detail, PanelState::On);
                }
            },
        )),
        MacosCommand::SetLensToggle { field, enabled } => {
            let label = match field.as_str() {
                "profile" => "Profile Corrections",
                "ca" => "Remove Chromatic Aberration",
                "builtin" => "Built-in Lens Profile",
                "file_correction" => "File Lens Correction",
                _ => return Err(format!("Unknown lens toggle: {field}")),
            };
            Ok(edit_recipe_step(
                core,
                active_gestures,
                None,
                Step::new(label, if enabled { "On" } else { "Off" }),
                |r| {
                    match field.as_str() {
                        "profile" => r.lens_profile = enabled,
                        "ca" => r.lens_ca = enabled,
                        "builtin" => r.lens_builtin = enabled,
                        "file_correction" => r.lens_file_correction = enabled,
                        _ => {}
                    }
                    if enabled {
                        r.panels.set(Panel::LensCorrections, PanelState::On);
                    }
                },
            ))
        }
        MacosCommand::SetDefringe {
            purple,
            green,
            gesture_id,
        } => {
            let p = (purple / 20.0).clamp(0.0, 1.0);
            let g = (green / 20.0).clamp(0.0, 1.0);
            Ok(edit_recipe_step(
                core,
                active_gestures,
                gesture_id,
                Step::new("Defringe", format!("{purple:.0} / {green:.0}")),
                |r| {
                    r.effects.defringe = [p, g];
                    r.panels.set(Panel::LensCorrections, PanelState::On);
                },
            ))
        }
        MacosCommand::SetUprightMode { mode } => {
            let Some(m) = parse_upright_mode(&mode) else {
                return Err(format!("Unknown upright mode: {mode}"));
            };
            Ok(core.set_upright_mode_headless(m))
        }
        MacosCommand::SetConstrainCrop { enabled } => Ok(edit_recipe_step(
            core,
            active_gestures,
            None,
            Step::new("Constrain Crop", if enabled { "On" } else { "Off" }),
            |r| {
                r.constrain_crop = enabled;
                if enabled {
                    r.panels.set(Panel::Transform, PanelState::On);
                }
            },
        )),
        MacosCommand::SetVignetteStyle { style } => {
            let s = match style.to_ascii_lowercase().as_str() {
                "color_priority" => VignetteStyle::ColorPriority,
                "paint_overlay" => VignetteStyle::PaintOverlay,
                _ => VignetteStyle::HighlightPriority,
            };
            Ok(edit_recipe_step(
                core,
                active_gestures,
                None,
                Step::new("Vignette Style", style),
                |r| {
                    r.effects.vignette_style = s;
                    r.panels.set(Panel::Effects, PanelState::On);
                },
            ))
        }
        MacosCommand::SetVignetteExtra {
            roundness,
            highlights,
            gesture_id,
        } => Ok(edit_recipe_step(
            core,
            active_gestures,
            gesture_id,
            Step::new("Post-Crop Vignetting", ""),
            |r| {
                if let Some(rn) = roundness {
                    r.effects.vignette_roundness = (rn / 100.0).clamp(-1.0, 1.0);
                }
                if let Some(hl) = highlights {
                    r.effects.vignette_highlights = (hl / 100.0).clamp(0.0, 1.0);
                }
                r.panels.set(Panel::Effects, PanelState::On);
            },
        )),
        MacosCommand::SetNegativeEnabled { enabled, film } => {
            let film_type = match film.as_deref().unwrap_or("colour") {
                "black_white" | "bw" => FilmType::BlackWhite,
                _ => FilmType::Colour,
            };
            Ok(core.set_negative_enabled_headless(enabled, film_type))
        }
        MacosCommand::ApplyPreset { id } => match core.apply_preset_headless(&id) {
            Ok(_) => Ok(true),
            Err(e) => Err(format!("{e:#}")),
        },
        MacosCommand::TogglePresetFavorite { id } => {
            core.presets.toggle_favorite(id);
            Ok(true)
        }
        MacosCommand::SetPresetFilter { query } => {
            core.presets.filter = query;
            Ok(true)
        }
        MacosCommand::SetLookFilter { query } => {
            core.looks.filter = query;
            Ok(true)
        }
        MacosCommand::JumpHistory { index } => {
            let mark = {
                let hist = core.document.edit.history();
                if index == 0 {
                    hist.start()
                } else {
                    let (rows, _) = hist.steps();
                    rows.get(index.saturating_sub(1))
                        .map(|r| r.at())
                        .unwrap_or_else(|| hist.start())
                }
            };
            Ok(core.jump_history_headless(mark))
        }
        MacosCommand::CreateSnapshot { name } => Ok(core.create_snapshot_headless(name).is_some()),
        MacosCommand::ApplySnapshot { id } => Ok(core.apply_snapshot_headless(id)),
        MacosCommand::RenameSnapshot { id, name } => Ok(core.rename_snapshot_headless(id, &name)),
        MacosCommand::DeleteSnapshot { id } => Ok(core.delete_snapshot_headless(id)),
        MacosCommand::SetZoom { level } => {
            core.set_zoom_headless(level);
            Ok(true)
        }
        MacosCommand::ToggleZoom { x, y } => {
            let anchor = x.zip(y).map(|(x, y)| [x, y]);
            core.toggle_zoom_headless(anchor);
            Ok(true)
        }
        MacosCommand::StepZoom { up } => {
            core.step_zoom_headless(up);
            Ok(true)
        }
        MacosCommand::PanZoom { dx_px, dy_px } => {
            core.pan_zoom_headless(dx_px, dy_px);
            Ok(true)
        }
        MacosCommand::SetVectorscopeShown { shown } => {
            core.set_vectorscope_shown_headless(shown);
            Ok(true)
        }
        MacosCommand::SetCurveHistogramShown { shown } => {
            core.set_curve_histogram_shown_headless(shown);
            Ok(true)
        }
        MacosCommand::SetPresetThumbnailsShown { shown } => {
            core.set_preset_thumbnails_shown_headless(shown);
            Ok(true)
        }
        MacosCommand::SetLookThumbnailsShown { shown } => {
            core.set_look_thumbnails_shown_headless(shown);
            Ok(true)
        }
        MacosCommand::ChangePanels { change } => {
            let pc = match change.to_ascii_lowercase().as_str() {
                "sides" => PanelChange::Sides,
                "all" => PanelChange::All,
                "left" => PanelChange::Toggle(WorkspacePanel::Left),
                "right" => PanelChange::Toggle(WorkspacePanel::Right),
                "filmstrip" => PanelChange::Toggle(WorkspacePanel::Filmstrip),
                "presets" => PanelChange::Toggle(WorkspacePanel::Presets),
                "adjustments" => PanelChange::Toggle(WorkspacePanel::Adjustments),
                _ => return Err(format!("Unknown panel change: {change}")),
            };
            Ok(core.change_panels_headless(pc))
        }
        MacosCommand::SetDevelopTab { tab } => {
            let t = match tab.to_ascii_lowercase().as_str() {
                "looks" => DevelopTab::Looks,
                "history" => DevelopTab::History,
                _ => DevelopTab::Presets,
            };
            core.set_develop_tab_headless(t);
            Ok(true)
        }
        MacosCommand::SetAutoAdvance { enabled } => {
            core.session.auto_advance = enabled;
            let _ = core.save_session_core();
            Ok(true)
        }
        MacosCommand::ToggleAutoSync => {
            core.session.auto_sync = !core.session.auto_sync;
            let _ = core.save_session_core();
            Ok(true)
        }
        MacosCommand::ToggleClipping => {
            core.toggle_clipping_headless();
            Ok(true)
        }
        MacosCommand::ToggleBefore => {
            core.toggle_before_headless();
            Ok(true)
        }
        MacosCommand::CopySettings => {
            let Some(metadata) = core.document.metadata.clone() else {
                return Ok(false);
            };
            let settings = rawmakase_app::app::develop::settings_transfer_state::Settings {
                recipe: core.document.edit.recipe().clone(),
                metadata,
            };
            core.clipboard = Some(
                rawmakase_app::app::develop::settings_transfer_state::Clipboard {
                    settings,
                    groups: rawmakase_app::model::settings_groups::GroupSelection::default(),
                },
            );
            core.messages.note("Settings copied");
            Ok(true)
        }
        MacosCommand::PasteSettings => {
            let Some(cb) = core.clipboard.clone() else {
                return Ok(false);
            };
            let Some(metadata) = core.document.metadata.clone() else {
                return Ok(false);
            };
            let out = rawmakase_app::model::settings_groups::transfer(
                rawmakase_app::model::settings_groups::Source {
                    recipe: &cb.settings.recipe,
                    metadata: &cb.settings.metadata,
                },
                core.document.edit.recipe(),
                &cb.groups,
                rawmakase_app::model::settings_groups::Target {
                    metadata: &metadata,
                    profiles: &core.document.profiles,
                },
                &core.libraries.lensfun,
            );
            let (changed, _) = core.change_edit_core(Some(Step::new("Paste Settings", "")), |r| {
                *r = out.recipe;
            });
            if changed {
                core.sync_undo_core();
                core.schedule_headless(true);
            }
            if out.notes.is_empty() {
                core.messages.note("Settings pasted");
            } else {
                core.messages
                    .warn(format!("Settings pasted · {}", out.notes.join(" · ")));
            }
            Ok(changed)
        }
        MacosCommand::PastePrevious => {
            let Some(previous) = core.previous_settings.clone() else {
                return Ok(false);
            };
            let Some(metadata) = core.document.metadata.clone() else {
                return Ok(false);
            };
            let groups = rawmakase_app::model::settings_groups::GroupSelection::default();
            let out = rawmakase_app::model::settings_groups::transfer(
                rawmakase_app::model::settings_groups::Source {
                    recipe: &previous.recipe,
                    metadata: &previous.metadata,
                },
                core.document.edit.recipe(),
                &groups,
                rawmakase_app::model::settings_groups::Target {
                    metadata: &metadata,
                    profiles: &core.document.profiles,
                },
                &core.libraries.lensfun,
            );
            let (changed, _) =
                core.change_edit_core(Some(Step::new("Paste from Previous", "")), |r| {
                    *r = out.recipe;
                });
            if changed {
                core.sync_undo_core();
                core.schedule_headless(true);
            }
            if out.notes.is_empty() {
                core.messages.note("Settings pasted");
            } else {
                core.messages
                    .warn(format!("Settings pasted · {}", out.notes.join(" · ")));
            }
            Ok(changed)
        }
        MacosCommand::DispatchKey {
            key,
            physical,
            shift,
            command,
            option,
            control,
            is_repeat,
            text_focused,
        } => Ok(dispatch_key_event(
            core,
            thumbs,
            &key,
            physical.as_deref(),
            shift,
            command,
            option,
            control,
            is_repeat,
            text_focused,
        )),
    }
}

fn apply_metadata_edit(core: &mut AppCore, edit: MetadataEdit, advance: bool) -> bool {
    let advance = advance || core.session.auto_advance;
    let Some(lib) = &mut core.library else {
        return false;
    };
    if core.module == Module::Develop {
        let Some(id) = core.document.catalog_photo else {
            return false;
        };
        match lib.edit_metadata(id, edit, advance) {
            Ok(moved) => {
                core.sync_undo_core();
                if let Some(next_id) = moved {
                    let _ = core.open_catalog_photo_headless(next_id);
                }
                true
            }
            Err(e) => {
                core.messages.fail(format!("Metadata not saved: {e:#}"));
                false
            }
        }
    } else {
        match lib.edit_shown_headless(edit, advance) {
            Ok(_) => {
                core.sync_undo_core();
                true
            }
            Err(e) => {
                core.messages.fail(format!("Metadata not saved: {e:#}"));
                false
            }
        }
    }
}

/// Authoritative keyboard shortcut dispatch routed through
/// [`AppCore::resolve_key_command`] (`crates/rawmakase-app/src/app/shell/menu_core.rs`)
/// so `Binding::context`, `Binding::guards` (`TYPING`, `BUSY`, `MODAL`),
/// `once_per_press` repeat rules, and physical-key fallbacks (e.g. Shift+1..9)
/// have one authoritative owner (`docs/shortcuts.md`).
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub(crate) fn dispatch_key_event(
    core: &mut AppCore,
    thumbs: &mut ThumbnailPixelStore,
    key_str: &str,
    physical_str: Option<&str>,
    shift: bool,
    command: bool,
    option: bool,
    control: bool,
    is_repeat: bool,
    text_focused: bool,
) -> bool {
    let physical = physical_str.and_then(parse_key_code);
    let Some(raw_key) = parse_key_code(key_str).or(physical) else {
        return false;
    };
    let mut mods = Mods::NONE;
    if command {
        mods = mods.with(Mods::CMD);
    }
    if shift {
        mods = mods.with(Mods::SHIFT);
    }
    if option {
        mods = mods.with(Mods::ALT);
    }
    if control {
        mods = mods.with(Mods::CTRL);
    }

    let press = Press {
        key: raw_key,
        physical,
        mods,
        repeat: is_repeat,
        occurrence: 0,
    };

    if let Some(cmd) = core.resolve_key_command(press, text_focused) {
        return execute_resolved_key_command(core, thumbs, cmd, shift);
    }

    // Non-keymap fallback keys when not typing and not busy/modal.
    if text_focused
        || core.activity.is_busy()
        || core.close.is_asking_to_quit()
        || core.close.is_confirming_work()
    {
        return false;
    }
    if raw_key == KeyCode::Enter
        && mods == Mods::NONE
        && core.module == Module::Library
        && let Some(id) = core.library.as_mut().and_then(|l| l.selected_or_first())
    {
        if let Some(lib) = &mut core.library {
            thumbs.clear_all_screen_slots(lib);
        }
        let _ = core.open_catalog_photo_headless(id);
        return true;
    }
    if raw_key == KeyCode::Escape
        && mods == Mods::NONE
        && core.module == Module::Library
        && let Some(lib) = &mut core.library
        && lib.view != rawmakase_app::app::library::core::View::Grid
    {
        lib.show_grid_view();
        thumbs.clear_all_screen_slots(lib);
        return true;
    }
    false
}

fn execute_resolved_key_command(
    core: &mut AppCore,
    thumbs: &mut ThumbnailPixelStore,
    cmd: &str,
    shift: bool,
) -> bool {
    if cmd == b::PANELS_ALL.command {
        return core.change_panels_headless(PanelChange::All);
    }
    if cmd == b::PANELS_SIDES.command {
        return core.change_panels_headless(PanelChange::Sides);
    }
    if cmd == b::PANELS_PRESETS.command {
        return core.change_panels_headless(PanelChange::Toggle(WorkspacePanel::Presets));
    }
    if cmd == b::PANELS_LEFT.command {
        return core.change_panels_headless(PanelChange::Toggle(WorkspacePanel::Left));
    }
    if cmd == b::PANELS_RIGHT.command {
        return core.change_panels_headless(PanelChange::Toggle(WorkspacePanel::Right));
    }
    if cmd == b::PANELS_FILMSTRIP.command {
        return core.change_panels_headless(PanelChange::Toggle(WorkspacePanel::Filmstrip));
    }
    if cmd == b::LIBRARY.command {
        if core.module == Module::Develop && !core.flush_headless() {
            return true;
        }
        core.module = Module::Library;
        if let Some(lib) = &mut core.library {
            lib.show_grid_view();
            thumbs.clear_all_screen_slots(lib);
        }
        return true;
    }
    if cmd == b::DEVELOP.command {
        if core.module == Module::Library
            && let Some(id) = core.library.as_mut().and_then(|l| l.selected_or_first())
        {
            if let Some(lib) = &mut core.library {
                thumbs.clear_all_screen_slots(lib);
            }
            let _ = core.open_catalog_photo_headless(id);
            return true;
        }
        return false;
    }

    // Ratings (0–5, Shift advances), Flags (P/X/U, Shift advances), Color labels (6–9).
    for (binding, stars) in [
        (&b::RATING_0, 0),
        (&b::RATING_1, 1),
        (&b::RATING_2, 2),
        (&b::RATING_3, 3),
        (&b::RATING_4, 4),
        (&b::RATING_5, 5),
    ] {
        if cmd == binding.command {
            apply_metadata_edit(core, MetadataEdit::Rating(stars), shift);
            return true;
        }
    }
    for (binding, flag) in [(&b::PICK, 1), (&b::REJECT, -1), (&b::UNFLAG, 0)] {
        if cmd == binding.command {
            apply_metadata_edit(core, MetadataEdit::Flag(flag), shift);
            return true;
        }
    }
    for (binding, label) in [
        (&b::LABEL_RED, "Red"),
        (&b::LABEL_YELLOW, "Yellow"),
        (&b::LABEL_GREEN, "Green"),
        (&b::LABEL_BLUE, "Blue"),
        (&b::LABEL_PURPLE, "Purple"),
    ] {
        if cmd == binding.command {
            apply_metadata_edit(core, MetadataEdit::ToggleLabel(label.to_string()), shift);
            return true;
        }
    }

    // Navigation (Develop uses `navigate_develop_headless` so unreadable photos
    // are skipped and selection never moves unless the load starts).
    if cmd == b::NEXT.command || cmd == b::GRID_NEXT.command {
        if core.module == Module::Develop {
            let _ = core.navigate_develop_headless(1);
            return true;
        }
        if let Some(lib) = &mut core.library {
            if lib.compare_open() {
                lib.compare_step_candidate(1);
            } else {
                lib.step(LibraryStep::By(1), shift && cmd == b::GRID_NEXT.command);
                ensure_loupe_photo_loaded(core);
            }
            return true;
        }
    }
    if cmd == b::PREVIOUS.command || cmd == b::GRID_PREVIOUS.command {
        if core.module == Module::Develop {
            let _ = core.navigate_develop_headless(-1);
            return true;
        }
        if let Some(lib) = &mut core.library {
            if lib.compare_open() {
                lib.compare_step_candidate(-1);
            } else {
                lib.step(
                    LibraryStep::By(-1),
                    shift && cmd == b::GRID_PREVIOUS.command,
                );
                ensure_loupe_photo_loaded(core);
            }
            return true;
        }
    }

    // Zoom (Develop & Library Loupe — `Context::LoupeZoom`).
    if cmd == b::ZOOM.command {
        core.toggle_zoom_headless(None);
        return true;
    }
    if cmd == b::ZOOM_FIT.command {
        core.set_zoom_headless(0.0);
        return true;
    }
    if cmd == b::ZOOM_100.command {
        core.set_zoom_headless(1.0);
        return true;
    }
    if cmd == b::ZOOM_IN.command {
        core.step_zoom_headless(true);
        return true;
    }
    if cmd == b::ZOOM_OUT.command {
        core.step_zoom_headless(false);
        return true;
    }

    // Library views, cell style, stacks, filters.
    if cmd == b::GRID_LOUPE.command
        && let Some(lib) = &mut core.library
    {
        lib.open_loupe_view();
        thumbs.clear_all_screen_slots(lib);
        ensure_loupe_photo_loaded(core);
        return true;
    }
    if cmd == b::GRID_COMPARE.command
        && let Some(lib) = &mut core.library
    {
        lib.open_compare_view();
        lib.clear_screen_slot(rawmakase_app::app::library::screen::ScreenSlot::Survey);
        return true;
    }
    if cmd == b::GRID_SURVEY.command
        && let Some(lib) = &mut core.library
    {
        lib.open_survey_view();
        lib.clear_screen_slot(rawmakase_app::app::library::screen::ScreenSlot::Compare);
        return true;
    }
    if cmd == b::LOUPE_CLOSE.command
        && let Some(lib) = &mut core.library
        && lib.view != rawmakase_app::app::library::core::View::Grid
    {
        lib.show_grid_view();
        thumbs.clear_all_screen_slots(lib);
        return true;
    }
    if cmd == b::GRID_CELL_STYLE.command
        && let Some(lib) = &mut core.library
    {
        lib.cycle_cell_style();
        return true;
    }
    if cmd == b::STACK_GROUP.command
        && let Some(lib) = &mut core.library
    {
        let ids = lib.selected_ids();
        lib.stack_action(StackAction::Group, ids);
        core.sync_undo_core();
        return true;
    }
    if cmd == b::STACK_UNSTACK.command
        && let Some(lib) = &mut core.library
    {
        let ids = lib.selected_ids();
        lib.stack_action(StackAction::Unstack, ids);
        core.sync_undo_core();
        return true;
    }
    if cmd == b::GRID_STACK_TOGGLE.command
        && let Some(lib) = &mut core.library
    {
        let ids = lib.selected_ids();
        lib.stack_action(StackAction::Toggle, ids);
        core.sync_undo_core();
        return true;
    }
    if cmd == b::FILTERS.command
        && let Some(lib) = &mut core.library
    {
        lib.filters.enabled = !lib.filters.enabled;
        lib.filter();
        return true;
    }

    // Develop commands.
    if cmd == b::TOGGLE_BLACK_WHITE.command {
        return core.toggle_treatment_headless();
    }
    if cmd == b::DEVELOP_AUTO.command {
        core.start_auto_core(AutoKind::Settings);
        return true;
    }
    if cmd == b::RESET.command {
        return core.reset_all_headless();
    }
    if cmd == b::NEW_SNAPSHOT.command {
        return core.create_snapshot_headless(None).is_some();
    }
    if cmd == b::CLIPPING.command {
        core.toggle_clipping_headless();
        return true;
    }
    if cmd == b::BEFORE_ONLY.command {
        core.toggle_before_headless();
        return true;
    }
    if cmd == b::AUTO_SYNC.command {
        core.session.auto_sync = !core.session.auto_sync;
        let _ = core.save_session_core();
        return true;
    }
    false
}

/// Updates Filmstrip (`PreviewSlot::Filmstrip`) thumbnail demand for `photo_ids`.
pub(crate) fn set_filmstrip_demand(
    core: &mut AppCore,
    thumbs: &mut ThumbnailPixelStore,
    photo_ids: &[i64],
) {
    let Some(library) = &mut core.library else {
        return;
    };
    if photo_ids.is_empty() {
        library.clear_preview_slot(PreviewSlot::Filmstrip);
        return;
    }
    let mut files = HashSet::with_capacity(photo_ids.len());
    let mut photos = HashSet::with_capacity(photo_ids.len());
    let mut clones = Vec::with_capacity(photo_ids.len());
    for &raw_id in photo_ids {
        let pid = PhotoId(raw_id);
        if let Some(photo) = library.photo(pid) {
            files.insert(photo.path.clone());
            photos.insert(pid);
            clones.push(photo.clone());
        }
    }
    library.set_preview_demand(
        PreviewSlot::Filmstrip,
        SlotDemand {
            files,
            photos,
            shown_at_once: photo_ids.len(),
        },
    );
    for photo in &clones {
        library.request_previews_in(PreviewSlot::Filmstrip, photo);
    }
    library.poll_previews();
    let _ = thumbs.sync_from_library(library);
}
