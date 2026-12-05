//! Serializable JSON DTOs and scope rasterizers crossing the Swift/Rust FFI
//! boundary for workspace, Library sidebar/rows/metadata, full Develop
//! inspector/sidebar, menus, and host dialogs.
use crate::RmHistogramData;
use crate::images::OwnedPixels;
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::develop::hdr_histogram;
use rawmakase_app::app::develop::ops::BANDS;
use rawmakase_app::app::driver;
use rawmakase_app::app::library::collections_core;
use rawmakase_app::app::library::core::View as LibraryView;
use rawmakase_app::app::library::facets_data::Attribute;
use rawmakase_app::app::library::filter::Label;
use rawmakase_app::app::library::sort::Sort;
use rawmakase_app::app::library::tree_core::{FolderNode, shown_count as folder_shown_count};
use rawmakase_app::app::looks::data as looks_data;
use rawmakase_app::app::shell::host::{DialogOrigin, HostDialogResult, HostRequest};
use rawmakase_app::catalog::CollectionKind;
use rawmakase_app::model::color_grading::{Region as GradingRegion, hue_degrees, whole_percent};
use rawmakase_app::model::effects::VignetteStyle;
use rawmakase_app::model::negative::FilmType;
use rawmakase_app::model::panels::{Panel, PanelState};
use rawmakase_app::model::params::ParameterId;
use rawmakase_app::model::recipe::{Recipe, Treatment};
use rawmakase_app::model::white_balance::NamedWhiteBalance;
use rawmakase_app::platform::menu::{Action, KeyEquivalent};
use rawmakase_app::rendered::{HDR_BINS_PER_STOP, Histogram, VECTORSCOPE_CELLS, Vectorscope};
use rawmakase_app::session::{DevelopTab, Module, WorkspacePanel};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Serialize)]
pub(crate) struct WorkspaceSnapshotDto {
    pub(crate) module: &'static str,
    pub(crate) has_catalog: bool,
    pub(crate) catalog_name: String,
    pub(crate) catalog_path: Option<String>,
    pub(crate) catalog_generation: u64,
    pub(crate) visible_count: u64,
    pub(crate) total_count: u64,
    pub(crate) selected_photo_id: Option<i64>,
    pub(crate) selected_count: usize,
    pub(crate) library_view: &'static str,
    pub(crate) cell_style: u8,
    pub(crate) panels_left: bool,
    pub(crate) panels_right: bool,
    pub(crate) panels_filmstrip: bool,
    pub(crate) panels_presets: bool,
    pub(crate) panels_adjustments: bool,
    pub(crate) develop_tab: &'static str,
    pub(crate) auto_advance: bool,
    pub(crate) auto_sync: bool,
    pub(crate) can_paste_settings: bool,
    pub(crate) can_paste_previous: bool,
    pub(crate) sync_target_count: usize,
    pub(crate) display_description: String,
    pub(crate) busy: bool,
    pub(crate) status_line: String,
    pub(crate) close_guard: CloseGuardSnapshotDto,
    pub(crate) develop: DevelopSnapshotDto,
}

#[derive(Serialize)]
pub(crate) struct CloseGuardSnapshotDto {
    pub(crate) asking_to_quit: bool,
    pub(crate) confirming_work: bool,
    pub(crate) waiting_for_work: bool,
    pub(crate) waits_for: Option<String>,
    pub(crate) save_failed: bool,
    pub(crate) save_late: bool,
}

#[derive(Serialize, Clone)]
pub(crate) struct ParamSliderDto {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) value: f32,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) default_value: f32,
    pub(crate) text: String,
    pub(crate) unit: &'static str,
    pub(crate) decimals: usize,
    pub(crate) signed: bool,
    pub(crate) reciprocal: bool,
}

#[derive(Serialize)]
pub(crate) struct DevelopSnapshotDto {
    pub(crate) photo_id: Option<i64>,
    pub(crate) file_name: String,
    pub(crate) is_rendered: bool,
    pub(crate) loading: bool,
    pub(crate) has_image: bool,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    pub(crate) render_failed: bool,
    pub(crate) surface_revision: u64,
    pub(crate) exposure: f32,
    pub(crate) temperature: f32,
    pub(crate) tint: f32,
    pub(crate) contrast: f32,
    pub(crate) exposure_slider: ParamSliderDto,
    pub(crate) temperature_slider: ParamSliderDto,
    pub(crate) tint_slider: ParamSliderDto,
    pub(crate) contrast_slider: ParamSliderDto,
    pub(crate) hdr_enabled: bool,
    pub(crate) hdr_master_due: bool,
    pub(crate) sdr_preview: bool,
    pub(crate) zoom_on: bool,
    pub(crate) zoom_level: f32,
    pub(crate) zoom_label: String,
    pub(crate) pan_x: f32,
    pub(crate) pan_y: f32,
    pub(crate) clipping_on: bool,
    pub(crate) before_on: bool,
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
    pub(crate) dirty: bool,
}

#[derive(Serialize)]
pub(crate) struct LibraryPhotoRowDto {
    pub(crate) id: i64,
    pub(crate) file_name: String,
    pub(crate) rating: u8,
    pub(crate) flag: i8,
    pub(crate) label: String,
    pub(crate) copy_name: String,
    pub(crate) selected: bool,
    pub(crate) active: bool,
    pub(crate) has_edits: bool,
    pub(crate) missing: bool,
    pub(crate) stack_count: u32,
    pub(crate) stack_collapsed: bool,
    pub(crate) is_virtual_copy: bool,
    pub(crate) cell_details: String,
}

#[derive(Serialize)]
pub(crate) struct LibraryRangeDto {
    pub(crate) total: u64,
    pub(crate) offset: u64,
    pub(crate) items: Vec<LibraryPhotoRowDto>,
}

#[derive(Serialize)]
pub(crate) struct FolderRowDto {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) depth: usize,
    pub(crate) count: usize,
    pub(crate) expanded: bool,
    pub(crate) selected: bool,
    pub(crate) missing: bool,
    pub(crate) has_children: bool,
}

#[derive(Serialize)]
pub(crate) struct CollectionRowDto {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) kind: &'static str,
    pub(crate) depth: usize,
    pub(crate) count: usize,
    pub(crate) selected: bool,
}

#[derive(Serialize)]
pub(crate) struct FacetValueDto {
    pub(crate) label: String,
    pub(crate) raw_value: Option<String>,
    pub(crate) count: usize,
    pub(crate) selected: bool,
}

#[derive(Serialize)]
pub(crate) struct FacetGroupDto {
    pub(crate) attribute: &'static str,
    pub(crate) title: &'static str,
    pub(crate) values: Vec<FacetValueDto>,
}

#[derive(Serialize)]
pub(crate) struct ActivePhotoInfoDto {
    pub(crate) id: i64,
    pub(crate) file_name: String,
    pub(crate) path: String,
    pub(crate) dimensions: String,
    pub(crate) camera: String,
    pub(crate) lens: String,
    pub(crate) exposure_line: String,
    pub(crate) shutter: String,
    pub(crate) aperture: String,
    pub(crate) iso: String,
    pub(crate) focal_length: String,
    pub(crate) date: String,
    pub(crate) rating: u8,
    pub(crate) flag: i8,
    pub(crate) label: String,
    pub(crate) copy_name: String,
    pub(crate) title: String,
    pub(crate) caption: String,
    pub(crate) missing: bool,
    pub(crate) is_virtual_copy: bool,
}

#[derive(Serialize)]
pub(crate) struct LibraryFilterStateDto {
    pub(crate) enabled: bool,
    pub(crate) flag: Option<i32>,
    pub(crate) min_rating: Option<i32>,
    pub(crate) labels: Vec<String>,
    pub(crate) query: String,
    pub(crate) sort: &'static str,
    pub(crate) reverse: bool,
    pub(crate) active_count: usize,
}

#[derive(Serialize)]
pub(crate) struct LibrarySidebarSnapshotDto {
    pub(crate) catalog_name: String,
    pub(crate) all_count: usize,
    pub(crate) visible_count: usize,
    pub(crate) quick_count: usize,
    pub(crate) previous_import_count: usize,
    pub(crate) active_source: String,
    pub(crate) active_source_name: String,
    pub(crate) view: &'static str,
    pub(crate) cell_style: u8,
    pub(crate) selected_ids: Vec<i64>,
    pub(crate) active_photo_id: Option<i64>,
    pub(crate) compare_select_id: Option<i64>,
    pub(crate) compare_candidate_id: Option<i64>,
    pub(crate) compare_active_candidate: bool,
    pub(crate) folders: Vec<FolderRowDto>,
    pub(crate) collections: Vec<CollectionRowDto>,
    pub(crate) filters: LibraryFilterStateDto,
    pub(crate) facets: Vec<FacetGroupDto>,
    pub(crate) active_info: Option<ActivePhotoInfoDto>,
}

#[derive(Serialize)]
pub(crate) struct PointColorSwatchDto {
    pub(crate) index: usize,
    pub(crate) source_rgb: [f32; 3],
    pub(crate) shift: [f32; 3],
    pub(crate) range: f32,
    pub(crate) variance: f32,
    pub(crate) visualizing: bool,
}

#[derive(Serialize)]
pub(crate) struct GradingWheelDto {
    pub(crate) region: &'static str,
    pub(crate) title: &'static str,
    pub(crate) hue_deg: f32,
    pub(crate) sat_pct: f32,
    pub(crate) lum_pct: f32,
}

#[derive(Serialize)]
pub(crate) struct ProfileOptionDto {
    pub(crate) index: Option<usize>,
    pub(crate) name: String,
    pub(crate) group: String,
    pub(crate) selected: bool,
}

#[derive(Serialize)]
pub(crate) struct DevelopInspectorSnapshotDto {
    pub(crate) has_photo: bool,
    pub(crate) is_rendered: bool,
    pub(crate) treatment: &'static str,
    pub(crate) wb_preset: String,
    pub(crate) profile_name: String,
    pub(crate) profile_amount: f32,
    pub(crate) profiles: Vec<ProfileOptionDto>,
    pub(crate) auto_in_effect: bool,
    pub(crate) auto_running: bool,
    pub(crate) hdr_enabled: bool,
    pub(crate) hdr_limit: f32,
    pub(crate) hdr_master_due: bool,
    pub(crate) sdr_preview: bool,
    pub(crate) hdr_note: String,
    pub(crate) sliders: BTreeMap<String, ParamSliderDto>,
    pub(crate) curve_rgb: Vec<[f32; 2]>,
    pub(crate) curve_red: Vec<[f32; 2]>,
    pub(crate) curve_green: Vec<[f32; 2]>,
    pub(crate) curve_blue: Vec<[f32; 2]>,
    pub(crate) point_colors: Vec<PointColorSwatchDto>,
    pub(crate) grading: Vec<GradingWheelDto>,
    pub(crate) ai_denoise_enabled: bool,
    pub(crate) ai_denoise_status: String,
    pub(crate) ai_denoise_model_installed: bool,
    pub(crate) lens_profile: bool,
    pub(crate) lens_ca: bool,
    pub(crate) lens_builtin: bool,
    pub(crate) defringe_purple: f32,
    pub(crate) defringe_green: f32,
    pub(crate) upright_mode: &'static str,
    pub(crate) upright_running: bool,
    pub(crate) constrain_crop: bool,
    pub(crate) vignette_style: &'static str,
    pub(crate) vignette_roundness: f32,
    pub(crate) vignette_highlights: f32,
    pub(crate) negative_enabled: bool,
    pub(crate) negative_film: &'static str,
    pub(crate) panel_enabled: BTreeMap<String, bool>,
    pub(crate) vectorscope_shown: bool,
    pub(crate) curve_histogram_shown: bool,
    pub(crate) zoom_on: bool,
    pub(crate) zoom_level: f32,
    pub(crate) zoom_pan: [f32; 2],
    pub(crate) zoom_label: String,
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
}

#[derive(Serialize)]
pub(crate) struct PresetItemDto {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) group: String,
    pub(crate) favorite: bool,
    pub(crate) compatible: bool,
    pub(crate) selected: bool,
}

#[derive(Serialize)]
pub(crate) struct LookItemDto {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) section: String,
    pub(crate) profile_index: Option<usize>,
    pub(crate) selected: bool,
}

#[derive(Serialize)]
pub(crate) struct SnapshotItemDto {
    pub(crate) id: i64,
    pub(crate) name: String,
}

#[derive(Serialize)]
pub(crate) struct HistoryItemDto {
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) current: bool,
}

#[derive(Serialize)]
pub(crate) struct DevelopSidebarSnapshotDto {
    pub(crate) active_tab: &'static str,
    pub(crate) preset_filter: String,
    pub(crate) look_filter: String,
    pub(crate) presets: Vec<PresetItemDto>,
    pub(crate) looks: Vec<LookItemDto>,
    pub(crate) snapshots: Vec<SnapshotItemDto>,
    pub(crate) history: Vec<HistoryItemDto>,
}

#[derive(Serialize)]
pub(crate) struct FileFilterDto {
    pub(crate) name: String,
    pub(crate) extensions: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct HostDialogRequestDto {
    pub(crate) id: u64,
    pub(crate) kind: &'static str,
    pub(crate) origin: &'static str,
    pub(crate) title: Option<String>,
    pub(crate) directory: Option<String>,
    pub(crate) file_name: Option<String>,
    pub(crate) multiple: bool,
    pub(crate) filters: Vec<FileFilterDto>,
}

impl HostDialogRequestDto {
    pub(crate) fn from_request(id: u64, origin: DialogOrigin, request: &HostRequest) -> Self {
        let origin = match origin {
            DialogOrigin::MainWindow => "main_window",
            DialogOrigin::PreferencesWindow => "preferences_window",
        };
        match request {
            HostRequest::PickFile {
                title,
                directory,
                filters,
                multiple,
            } => Self {
                id,
                kind: "pick_file",
                origin,
                title: title.clone(),
                directory: directory.as_ref().map(|p| p.to_string_lossy().into_owned()),
                file_name: None,
                multiple: *multiple,
                filters: filters
                    .iter()
                    .map(|f| FileFilterDto {
                        name: f.name.clone(),
                        extensions: f.extensions.clone(),
                    })
                    .collect(),
            },
            HostRequest::PickFolder { title, directory } => Self {
                id,
                kind: "pick_folder",
                origin,
                title: title.clone(),
                directory: directory.as_ref().map(|p| p.to_string_lossy().into_owned()),
                file_name: None,
                multiple: false,
                filters: Vec::new(),
            },
            HostRequest::SaveFile {
                title,
                directory,
                file_name,
                filters,
            } => Self {
                id,
                kind: "save_file",
                origin,
                title: title.clone(),
                directory: directory.as_ref().map(|p| p.to_string_lossy().into_owned()),
                file_name: file_name.clone(),
                multiple: false,
                filters: filters
                    .iter()
                    .map(|f| FileFilterDto {
                        name: f.name.clone(),
                        extensions: f.extensions.clone(),
                    })
                    .collect(),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum HostDialogCompletionDto {
    Cancelled,
    Path { path: String },
    Paths { paths: Vec<String> },
}

impl HostDialogCompletionDto {
    pub(crate) fn into_result(self) -> HostDialogResult {
        match self {
            Self::Cancelled => HostDialogResult::Cancelled,
            Self::Path { path } => HostDialogResult::Picked(vec![PathBuf::from(path)]),
            Self::Paths { paths } => {
                HostDialogResult::Picked(paths.into_iter().map(PathBuf::from).collect())
            }
        }
    }
}

#[derive(Serialize)]
pub(crate) struct MenuKeyDto {
    pub(crate) key: String,
    pub(crate) command: bool,
    pub(crate) shift: bool,
    pub(crate) option: bool,
    pub(crate) control: bool,
}

impl From<KeyEquivalent> for MenuKeyDto {
    fn from(k: KeyEquivalent) -> Self {
        Self {
            key: k.key,
            command: k.command,
            shift: k.shift,
            option: k.option,
            control: k.control,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct MenuItemStateDto {
    pub(crate) action: &'static str,
    pub(crate) enabled: bool,
    pub(crate) checked: bool,
    pub(crate) key: Option<MenuKeyDto>,
}

pub(crate) fn action_name(action: Action) -> &'static str {
    match action {
        Action::Preferences => "preferences",
        Action::NewCatalog => "new_catalog",
        Action::OpenCatalog => "open_catalog",
        Action::AddFolder => "add_folder",
        Action::ImportPhotos => "import_photos",
        Action::Export => "export",
        Action::EditIn => "edit_in",
        Action::Close => "close",
        Action::Undo => "undo",
        Action::Redo => "redo",
        Action::Cut => "cut",
        Action::Copy => "copy",
        Action::Paste => "paste",
        Action::SelectAll => "select_all",
        Action::Library => "library",
        Action::Develop => "develop",
        Action::MergeHdr => "merge_hdr",
        Action::MergePano => "merge_pano",
        Action::AutoStack => "auto_stack",
        Action::Sidebar => "sidebar",
        Action::Inspector => "inspector",
        Action::Filmstrip => "filmstrip",
        Action::Histogram => "histogram",
        Action::Vectorscope => "vectorscope",
        Action::LightsOut => "lights_out",
        Action::Fullscreen => "fullscreen",
        Action::Shortcuts => "shortcuts",
        Action::ReportIssue => "report_issue",
    }
}

pub(crate) fn parse_action_name(name: &str) -> Option<Action> {
    Action::ALL.into_iter().find(|a| action_name(*a) == name)
}

fn slider_dto(
    id: ParameterId,
    recipe: &Recipe,
    default_recipe: &Recipe,
    meta: Option<&rawmakase_app::camera_data::Metadata>,
) -> ParamSliderDto {
    let resolved = id.for_photo(meta);
    let d = resolved.descriptor();
    let raw = resolved.value(recipe);
    let unit = if resolved == ParameterId::Temperature {
        " K"
    } else if matches!(
        resolved,
        ParameterId::Straighten | ParameterId::TransformRotate
    ) {
        "°"
    } else if resolved == ParameterId::SharpeningRadius {
        " px"
    } else {
        ""
    };
    ParamSliderDto {
        id: id.name().to_string(),
        label: d.label.to_string(),
        value: resolved.shown(raw) as f32,
        min: resolved.shown(*d.interactive.start()) as f32,
        max: resolved.shown(*d.interactive.end()) as f32,
        default_value: resolved.shown(resolved.value(default_recipe)) as f32,
        text: resolved.text(raw),
        unit,
        decimals: d.display.decimals,
        signed: d.display.signed,
        reciprocal: matches!(d.scale(), rawmakase_app::model::params::Scale::Reciprocal),
    }
}

fn zoom_label(on: bool, level: f32) -> String {
    if !on {
        "Fit".to_string()
    } else {
        let pct = (level * 100.0).round();
        format!("{pct:.0}%")
    }
}

fn library_view_name(view: LibraryView) -> &'static str {
    match view {
        LibraryView::Grid => "grid",
        LibraryView::Loupe => "loupe",
        LibraryView::Compare => "compare",
        LibraryView::Survey => "survey",
    }
}

fn develop_tab_name(tab: DevelopTab) -> &'static str {
    match tab {
        DevelopTab::Presets => "presets",
        DevelopTab::Looks => "looks",
        DevelopTab::History => "history",
    }
}

fn sort_name(sort: Sort) -> &'static str {
    match sort {
        Sort::CaptureTime => "capture_time",
        Sort::FileName => "filename",
        Sort::Rating => "rating",
        Sort::Pick => "flag",
        Sort::LabelColor => "label",
        Sort::LabelText => "label_text",
        Sort::EditTime => "edit_time",
        Sort::AddedOrder => "added",
        Sort::Extension => "extension",
        Sort::AspectRatio => "aspect_ratio",
        Sort::Custom => "custom",
    }
}

fn label_name(label: &Label) -> String {
    match label {
        Label::Color(name) => name.to_ascii_lowercase(),
        Label::None => "none".to_string(),
        Label::Other => "other".to_string(),
    }
}

pub(crate) fn build_workspace_snapshot(core: &AppCore) -> WorkspaceSnapshotDto {
    let has_catalog = core.library.is_some();
    let catalog_name = core
        .library
        .as_ref()
        .map(|l| l.session.catalog().location().name())
        .unwrap_or_default();
    let visible_count = core.library.as_ref().map_or(0, |l| l.shown_count() as u64);
    let total_count = core
        .library
        .as_ref()
        .map_or(0, |l| l.session.photos().len() as u64);
    let selected_photo_id = core
        .library
        .as_ref()
        .and_then(|l| l.selected())
        .map(|id| id.0);
    let selected_count = core
        .library
        .as_ref()
        .map_or(0, |l| l.selection.selected.len());
    let library_view = core
        .library
        .as_ref()
        .map_or("grid", |l| library_view_name(l.view));
    let cell_style = core.library.as_ref().map_or(0, |l| l.cell_style);
    let waits_for = driver::WORK
        .iter()
        .find_map(|row| {
            row.core
                .then(|| core.core_closing_label(row.kind))
                .flatten()
        })
        .map(|cow| cow.into_owned());
    let catalog_path = core.library.as_ref().map(|l| {
        let rawmakase_app::catalog::CatalogLocation::File(path) = l.session.catalog().location();
        path.to_string_lossy().into_owned()
    });
    let catalog_generation = core.library.as_ref().map_or(0, |l| l.session.generation());
    let recipe = core.document.edit.recipe();
    let meta = core.document.metadata.as_ref();
    let is_rendered = meta.is_some_and(|m| m.is_rendered());
    let default_recipe = Recipe::default();
    let exposure_slider = slider_dto(ParameterId::Exposure, recipe, &default_recipe, meta);
    let temperature_slider = slider_dto(ParameterId::Temperature, recipe, &default_recipe, meta);
    let tint_slider = slider_dto(ParameterId::Tint, recipe, &default_recipe, meta);
    let contrast_slider = slider_dto(ParameterId::Contrast, recipe, &default_recipe, meta);
    let file_name = core
        .document
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .or_else(|| {
            let id = core.document.catalog_photo?;
            core.library
                .as_ref()
                .and_then(|l| l.photo(id))
                .map(|p| p.filename.clone())
        })
        .unwrap_or_default();
    let load_error = core.document.failed.clone();
    let render_failed = core.preview.failed;

    WorkspaceSnapshotDto {
        module: match core.module {
            Module::Library => "library",
            Module::Develop => "develop",
        },
        has_catalog,
        catalog_name,
        catalog_path,
        catalog_generation,
        visible_count,
        total_count,
        selected_photo_id,
        selected_count,
        library_view,
        cell_style,
        panels_left: core.panel_shown_core(WorkspacePanel::Left),
        panels_right: core.panel_shown_core(WorkspacePanel::Right),
        panels_filmstrip: core.panel_shown_core(WorkspacePanel::Filmstrip),
        panels_presets: core.panel_shown_core(WorkspacePanel::Presets),
        panels_adjustments: core.panel_shown_core(WorkspacePanel::Adjustments),
        develop_tab: develop_tab_name(core.panels.develop_tab),
        auto_advance: core.session.auto_advance,
        auto_sync: core.session.auto_sync,
        can_paste_settings: core.clipboard.is_some(),
        can_paste_previous: core.previous_settings.is_some(),
        sync_target_count: selected_count.saturating_sub(1),
        display_description: if core.preview.hdr_potential > 1.05 {
            format!("Display P3 · HDR ({:.1}x)", core.preview.hdr_headroom)
        } else {
            "Display P3".to_string()
        },
        busy: core.activity.is_busy(),
        status_line: core.messages.line().to_string(),
        close_guard: CloseGuardSnapshotDto {
            asking_to_quit: core.close.is_asking_to_quit(),
            confirming_work: core.close.is_confirming_work(),
            waiting_for_work: core.close.is_waiting_for_work(),
            waits_for,
            save_failed: core.document.edit.save_state().needs_save()
                && core.close.is_confirming_work()
                && !core.close.is_waiting_for_work(),
            save_late: core.autosave.busy() && core.close.is_waiting_for_work(),
        },
        develop: DevelopSnapshotDto {
            photo_id: core.document.catalog_photo.map(|id| id.0),
            file_name,
            is_rendered,
            loading: core.document.loading(),
            has_image: core.document.full().is_some()
                || core.preview.whole_surface.is_some()
                || core.preview.embedded.is_some(),
            status: core.preview.status.clone(),
            error: load_error,
            render_failed,
            surface_revision: core.preview.surface_revision,
            exposure: exposure_slider.value,
            temperature: temperature_slider.value,
            tint: tint_slider.value,
            contrast: contrast_slider.value,
            exposure_slider,
            temperature_slider,
            tint_slider,
            contrast_slider,
            hdr_enabled: recipe.hdr.enabled,
            hdr_master_due: core.preview.hdr_headroom_due(recipe).is_some(),
            sdr_preview: core.preview.sdr_preview,
            zoom_on: core.preview.zoom.on,
            zoom_level: core.preview.zoom.level,
            zoom_label: zoom_label(core.preview.zoom.on, core.preview.zoom.level),
            pan_x: core.preview.zoom.pan[0],
            pan_y: core.preview.zoom.pan[1],
            clipping_on: core.preview.clipping.any(),
            before_on: core.preview.before_only,
            can_undo: core.can_undo_core(),
            can_redo: core.can_redo_core(),
            dirty: core.document.edit.save_state().needs_save(),
        },
    }
}

pub(crate) fn build_library_sidebar_snapshot(core: &mut AppCore) -> LibrarySidebarSnapshotDto {
    let Some(lib) = &mut core.library else {
        return LibrarySidebarSnapshotDto {
            catalog_name: String::new(),
            all_count: 0,
            visible_count: 0,
            quick_count: 0,
            previous_import_count: 0,
            active_source: String::new(),
            active_source_name: "All Photographs".to_string(),
            view: "grid",
            cell_style: 0,
            selected_ids: Vec::new(),
            active_photo_id: None,
            compare_select_id: None,
            compare_candidate_id: None,
            compare_active_candidate: false,
            folders: Vec::new(),
            collections: Vec::new(),
            filters: LibraryFilterStateDto {
                enabled: true,
                flag: None,
                min_rating: None,
                labels: Vec::new(),
                query: String::new(),
                sort: "capture_time",
                reverse: false,
                active_count: 0,
            },
            facets: Vec::new(),
            active_info: None,
        };
    };

    let catalog_name = lib.session.catalog().location().name();
    let all_count = lib.session.photos().len();
    let visible_count = lib.visible.len();
    let quick_count = lib
        .quick()
        .map_or(0, |id| lib.members_of_collection(id).len());
    let previous_import_count = lib.session.previous_import().len();
    let active_source = if lib.filters.previous_import {
        "previous_import".to_string()
    } else if lib.showing_quick() {
        "quick".to_string()
    } else {
        lib.source_key()
    };
    let active_source_name = lib.source_name();

    // Build folders tree using `tree_core::FolderNode`.
    let mut folder_rows = Vec::new();
    let anchors = lib.anchors();
    let mut roots_map: Vec<(rawmakase_app::catalog::RootId, FolderNode)> = Vec::new();
    for (root_id, logical, path) in &anchors {
        if logical.is_empty() {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            roots_map.push((*root_id, FolderNode::root(*root_id, name, path.clone())));
        }
    }
    let located: HashMap<&str, &std::path::Path> = HashMap::new();
    for folder in lib.session.folders() {
        if let Some((_, root_node)) = roots_map.iter_mut().find(|(id, _)| *id == folder.root) {
            root_node.insert(folder, &located);
        }
    }
    for (_, root_node) in &mut roots_map {
        root_node.finish();
        flatten_folder_node(
            root_node,
            0,
            lib.subfolders_shown,
            &lib.expanded,
            &lib.selected_folders,
            lib,
            &mut folder_rows,
        );
    }

    // Build collections & smart collections tree using `collections_core::tree`.
    let mut collection_rows = Vec::new();
    let smart_counts: HashMap<rawmakase_app::catalog::CollectionId, collections_core::SmartCount> =
        lib.session
            .collections()
            .iter()
            .filter(|c| c.kind == CollectionKind::Smart)
            .map(|c| {
                let count =
                    collections_core::SmartCount::Photos(lib.members_of_collection(c.id).len());
                (c.id, count)
            })
            .collect();
    let coll_tree = collections_core::tree(
        lib.session.collections(),
        lib.session.collection_photos(),
        &smart_counts,
        lib.session.catalog().target_collection().ok().flatten(),
    );
    for node in &coll_tree {
        flatten_collection_node(node, 0, lib.filters.collection, &mut collection_rows);
    }

    // Build Metadata facets (Camera, Lens, ISO, Focal Length).
    lib.load_facets();
    let facet_specs: [(Attribute, &'static str, &'static str); 4] = [
        (Attribute::Camera, "camera", "Camera"),
        (Attribute::Lens, "lens", "Lens"),
        (Attribute::Iso, "iso", "ISO"),
        (Attribute::FocalLength, "focal_length", "Focal Length"),
    ];
    let mut facets = Vec::with_capacity(facet_specs.len());
    for (attr, attr_key, title) in facet_specs {
        let counts = lib.filters.counts(
            lib.session.photos(),
            |p| lib.availability.is_available(p),
            lib.facets(),
            attr,
        );
        let chosen = lib.filters.metadata.get(&attr);
        let values: Vec<FacetValueDto> = counts
            .values
            .into_iter()
            .take(12)
            .map(|(val, count)| {
                let selected = chosen.is_some_and(|set| set.contains(&val));
                let label = val.clone().unwrap_or_else(|| "Unknown".to_string());
                FacetValueDto {
                    label,
                    raw_value: val,
                    count,
                    selected,
                }
            })
            .collect();
        facets.push(FacetGroupDto {
            attribute: attr_key,
            title,
            values,
        });
    }

    // Active photo metadata & EXIF info.
    let active_info_raw = lib.active_info();
    let active_info = lib.selected().and_then(|id| {
        let photo = lib.photo(id)?.clone();
        let info = active_info_raw.as_ref();
        let dimensions = info.and_then(|i| i.dimensions_text()).unwrap_or_default();
        let camera = info.and_then(|i| i.camera.clone()).unwrap_or_default();
        let lens = info.and_then(|i| i.lens.clone()).unwrap_or_default();
        let shutter = info.and_then(|i| i.shutter_text()).unwrap_or_default();
        let aperture = info.and_then(|i| i.aperture_text()).unwrap_or_default();
        let iso = info.and_then(|i| i.iso_text()).unwrap_or_default();
        let focal_length = info.and_then(|i| i.focal_text()).unwrap_or_default();
        let exposure_line = [
            (!shutter.is_empty()).then_some(shutter.as_str()),
            (!aperture.is_empty()).then_some(aperture.as_str()),
            (!iso.is_empty()).then_some(iso.as_str()),
            (!focal_length.is_empty()).then_some(focal_length.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ·  ");
        let date = photo.capture_text();
        let desc = lib.session.catalog().descriptive(photo.id).ok();
        let title = desc
            .as_ref()
            .and_then(|d| match d.title.as_ref()? {
                rawmakase_app::metadata::Value::Set(lang) => lang.default_text().map(str::to_owned),
                rawmakase_app::metadata::Value::Cleared => None,
            })
            .unwrap_or_default();
        let caption = desc
            .as_ref()
            .and_then(|d| match d.caption.as_ref()? {
                rawmakase_app::metadata::Value::Set(lang) => lang.default_text().map(str::to_owned),
                rawmakase_app::metadata::Value::Cleared => None,
            })
            .unwrap_or_default();
        Some(ActivePhotoInfoDto {
            id: photo.id.0,
            file_name: photo.filename.clone(),
            path: photo.path.to_string_lossy().into_owned(),
            dimensions,
            camera,
            lens,
            exposure_line,
            shutter,
            aperture,
            iso,
            focal_length,
            date,
            rating: photo.rating.clamp(0, 5) as u8,
            flag: photo.flag.clamp(-1, 1) as i8,
            label: photo.label.clone(),
            copy_name: photo.copy_name.clone(),
            title,
            caption,
            missing: !lib.is_available(&photo.path),
            is_virtual_copy: photo.master.is_some(),
        })
    });

    let active_filter_count = usize::from(!lib.filters.flags.is_empty())
        + usize::from(lib.filters.rating.is_some())
        + lib.filters.labels.len()
        + usize::from(!lib.filters.query.is_empty())
        + lib
            .filters
            .metadata
            .values()
            .map(|v| v.len())
            .sum::<usize>();

    LibrarySidebarSnapshotDto {
        catalog_name,
        all_count,
        visible_count,
        quick_count,
        previous_import_count,
        active_source,
        active_source_name,
        view: library_view_name(lib.view),
        cell_style: lib.cell_style,
        selected_ids: lib.selected_ids().into_iter().map(|id| id.0).collect(),
        active_photo_id: lib.selected().map(|id| id.0),
        compare_select_id: lib.compare_select.map(|id| id.0),
        compare_candidate_id: lib.compare_candidate.map(|id| id.0),
        compare_active_candidate: lib.compare_active_candidate,
        folders: folder_rows,
        collections: collection_rows,
        filters: LibraryFilterStateDto {
            enabled: lib.filters.enabled,
            flag: lib.filters.flags.iter().next().copied(),
            min_rating: lib.filters.rating,
            labels: lib.filters.labels.iter().map(label_name).collect(),
            query: lib.filters.query.clone(),
            sort: sort_name(lib.filters.sort),
            reverse: lib.filters.reverse,
            active_count: active_filter_count,
        },
        facets,
        active_info,
    }
}

fn flatten_folder_node(
    node: &FolderNode,
    depth: usize,
    subfolders: bool,
    expanded: &std::collections::HashSet<String>,
    selected: &rawmakase_app::app::library::folder_selection::FolderSelection,
    lib: &rawmakase_app::app::library::core::LibraryCore,
    out: &mut Vec<FolderRowDto>,
) {
    let is_expanded = depth == 0 || expanded.contains(&node.key);
    let has_children = !node.children.is_empty();
    let missing = !lib.is_available(&node.path);
    out.push(FolderRowDto {
        key: node.key.clone(),
        name: node.name.clone(),
        depth,
        count: folder_shown_count(node, subfolders),
        expanded: is_expanded,
        selected: selected.contains(&node.key),
        missing,
        has_children,
    });
    if is_expanded {
        for child in node.children.values() {
            flatten_folder_node(child, depth + 1, subfolders, expanded, selected, lib, out);
        }
    }
}

fn flatten_collection_node(
    node: &collections_core::CollectionNode,
    depth: usize,
    active: Option<rawmakase_app::catalog::CollectionId>,
    out: &mut Vec<CollectionRowDto>,
) {
    let kind = if node.set {
        "set"
    } else if node.smart.is_some() {
        "smart"
    } else {
        "collection"
    };
    let count = match node.smart {
        Some(collections_core::SmartCount::Photos(n)) => n,
        _ => node.count,
    };
    out.push(CollectionRowDto {
        id: node.id.0,
        name: node.name.clone(),
        kind,
        depth,
        count,
        selected: active == Some(node.id),
    });
    for child in &node.children {
        flatten_collection_node(child, depth + 1, active, out);
    }
}

pub(crate) fn build_develop_inspector_snapshot(core: &AppCore) -> DevelopInspectorSnapshotDto {
    let recipe = core.document.edit.recipe();
    let meta = core.document.metadata.as_ref();
    let is_rendered = meta.is_some_and(|m| m.is_rendered());
    let default_recipe = core
        .photo_defaults_core()
        .map(|d| d.recipe)
        .unwrap_or_default();

    // Populate ALL ParameterId sliders directly from `rawmakase-model` descriptors.
    let mut sliders = BTreeMap::new();
    for id in ParameterId::ALL {
        sliders.insert(
            id.name().to_string(),
            slider_dto(id, recipe, &default_recipe, meta),
        );
    }
    // Add HSL (8 bands × 3 channels) & B&W Mix (8 bands) sliders.
    let channels = [("hue", "Hue"), ("sat", "Saturation"), ("lum", "Luminance")];
    for (i, band) in BANDS.iter().enumerate() {
        for (c, (ch_key, ch_label)) in channels.iter().enumerate() {
            let val = (recipe.hsl[i][c] * 100.0).round();
            let id_str = format!("band{}.{ch_key}", i + 1);
            sliders.insert(
                id_str.clone(),
                ParamSliderDto {
                    id: id_str,
                    label: format!("{band} {ch_label}"),
                    value: val,
                    min: -100.0,
                    max: 100.0,
                    default_value: 0.0,
                    text: if val > 0.0 {
                        format!("+{val:.0}")
                    } else {
                        format!("{val:.0}")
                    },
                    unit: "",
                    decimals: 0,
                    signed: true,
                    reciprocal: false,
                },
            );
        }
        let gval = (recipe.effects.gray_mix[i] * 100.0).round();
        let gid = format!("band{}.gray", i + 1);
        sliders.insert(
            gid.clone(),
            ParamSliderDto {
                id: gid,
                label: (*band).to_string(),
                value: gval,
                min: -100.0,
                max: 100.0,
                default_value: 0.0,
                text: if gval > 0.0 {
                    format!("+{gval:.0}")
                } else {
                    format!("{gval:.0}")
                },
                unit: "",
                decimals: 0,
                signed: true,
                reciprocal: false,
            },
        );
    }

    // White balance preset name: Auto, exact NamedWhiteBalance match, As Shot
    // (matches the photo's as-shot WB), or Custom.
    let wb_preset = if recipe.auto_white_balance.is_some() {
        "Auto".to_string()
    } else if !is_rendered {
        let as_shot_match = meta.is_some_and(|m| {
            let mut base = Recipe::default();
            base.reset_white_balance(m);
            (recipe.temperature - base.temperature).abs() < 1.0
                && (recipe.tint - base.tint).abs() < 0.5
        });
        if as_shot_match {
            "As Shot".to_string()
        } else {
            NamedWhiteBalance::ALL
                .into_iter()
                .find(|w| {
                    let v = w.values();
                    (recipe.temperature - v.temperature).abs() < 1.0
                        && (recipe.tint - v.tint).abs() < 0.5
                })
                .map(|w| w.name().to_string())
                .unwrap_or_else(|| "Custom".to_string())
        }
    } else if recipe.incremental_temperature.abs() < 0.5 && recipe.incremental_tint.abs() < 0.5 {
        "As Shot".to_string()
    } else {
        "Custom".to_string()
    };

    // Profiles list.
    let mut profiles = Vec::with_capacity(core.document.profiles.len() + 1);
    profiles.push(ProfileOptionDto {
        index: None,
        name: "Default (camera matrix)".to_string(),
        group: "Profiles".to_string(),
        selected: recipe.profile.is_none(),
    });
    for (idx, prof) in core.document.profiles.iter().enumerate() {
        let selected = recipe
            .profile
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, prof) || cur.name == prof.name);
        profiles.push(ProfileOptionDto {
            index: Some(idx),
            name: prof.name.clone(),
            group: "Camera Profiles".to_string(),
            selected,
        });
    }
    let profile_name = recipe
        .profile
        .as_ref()
        .map_or_else(|| "Default (camera matrix)".to_string(), |p| p.name.clone());

    // HDR status note (`docs/hdr.md`).
    let hdr_master_due = core.preview.hdr_headroom_due(recipe).is_some();
    let hdr_note = if !recipe.hdr.enabled {
        String::new()
    } else if core.preview.sdr_preview {
        "Showing SDR rendition (Preview for SDR display)".to_string()
    } else if let Err(e) = recipe.checked() {
        format!("Showing SDR rendition: {e}")
    } else if core.preview.hdr_potential <= 1.05 {
        "SDR display · HDR master renders for histogram & export".to_string()
    } else {
        format!(
            "HDR master active · {:.1} stops headroom",
            core.preview.hdr_headroom.max(1.0).log2()
        )
    };

    // Point Color swatches.
    let point_colors = recipe
        .point_colors
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let lin = s.source_prophoto();
            let rgb = [
                rawmakase_app::color::srgb_encode(lin[0].clamp(0.0, 1.0)),
                rawmakase_app::color::srgb_encode(lin[1].clamp(0.0, 1.0)),
                rawmakase_app::color::srgb_encode(lin[2].clamp(0.0, 1.0)),
            ];
            PointColorSwatchDto {
                index: i,
                source_rgb: rgb,
                shift: [s.shift[0] * 100.0, s.shift[1] * 100.0, s.shift[2] * 100.0],
                range: s.range * 100.0,
                variance: s.variance * 100.0,
                visualizing: core.preview.visualized_point_color == Some(i),
            }
        })
        .collect();

    // Color Grading wheels.
    let grading = GradingRegion::ALL
        .into_iter()
        .map(|reg| {
            let g = reg.grade(recipe);
            let region_key = match reg {
                GradingRegion::Shadows => "shadows",
                GradingRegion::Midtones => "midtones",
                GradingRegion::Highlights => "highlights",
                GradingRegion::Global => "global",
            };
            GradingWheelDto {
                region: region_key,
                title: reg.title(),
                hue_deg: hue_degrees(g[0]),
                sat_pct: whole_percent(g[1]),
                lum_pct: whole_percent(g[2]),
            }
        })
        .collect();

    // Panel switches map.
    let mut panel_enabled = BTreeMap::new();
    for (p, key) in [
        (Panel::ToneCurve, "tone_curve"),
        (Panel::ColorMixer, "color_mixer"),
        (Panel::BlackWhiteMix, "black_white_mix"),
        (Panel::ColorGrading, "color_grading"),
        (Panel::Detail, "detail"),
        (Panel::LensCorrections, "lens_corrections"),
        (Panel::Transform, "transform"),
        (Panel::Effects, "effects"),
        (Panel::Calibration, "calibration"),
    ] {
        panel_enabled.insert(key.to_string(), recipe.panels.state(p) == PanelState::On);
    }

    let ai_denoise_status = match core.document.ai.status() {
        None => {
            if core.ai_denoise_model.path().is_some() {
                "Ready".to_string()
            } else {
                "Model not installed".to_string()
            }
        }
        Some(rawmakase_app::ai_denoise::State::Queued) => "Queued…".to_string(),
        Some(rawmakase_app::ai_denoise::State::Running(p)) => {
            format!("Denoising {:.0}%…", p * 100.0)
        }
        Some(rawmakase_app::ai_denoise::State::Partial(_)) => "Refining tiles…".to_string(),
        Some(rawmakase_app::ai_denoise::State::Ready(_)) => "Denoised".to_string(),
        Some(rawmakase_app::ai_denoise::State::Failed(msg)) => msg.clone(),
    };

    let upright_mode = match recipe.upright.mode {
        rawmakase_app::model::transform::UprightMode::Off => "off",
        rawmakase_app::model::transform::UprightMode::Auto => "auto",
        rawmakase_app::model::transform::UprightMode::Full => "full",
        rawmakase_app::model::transform::UprightMode::Level => "level",
        rawmakase_app::model::transform::UprightMode::Vertical => "vertical",
        rawmakase_app::model::transform::UprightMode::Guided => "guided",
    };

    let vignette_style = match recipe.effects.vignette_style {
        VignetteStyle::HighlightPriority => "highlight_priority",
        VignetteStyle::ColorPriority => "color_priority",
        VignetteStyle::PaintOverlay => "paint_overlay",
    };

    let negative_film = match recipe.negative.as_ref().map(|n| n.film) {
        Some(FilmType::BlackWhite) => "black_white",
        _ => "colour",
    };

    DevelopInspectorSnapshotDto {
        has_photo: core.document.metadata.is_some() || core.document.full().is_some(),
        is_rendered,
        treatment: match recipe.treatment() {
            Treatment::Color => "color",
            Treatment::BlackWhite => "black_white",
        },
        wb_preset,
        profile_name,
        profile_amount: (recipe.profile_amount * 100.0).round(),
        profiles,
        auto_in_effect: core.auto_in_effect_core(),
        auto_running: core.document.auto.is_running(),
        hdr_enabled: recipe.hdr.enabled,
        hdr_limit: recipe.hdr.limit,
        hdr_master_due,
        sdr_preview: core.preview.sdr_preview,
        hdr_note,
        sliders,
        curve_rgb: recipe.curve.points.clone(),
        curve_red: recipe.effects.channels[0].points.clone(),
        curve_green: recipe.effects.channels[1].points.clone(),
        curve_blue: recipe.effects.channels[2].points.clone(),
        point_colors,
        grading,
        ai_denoise_enabled: recipe.ai_denoise.enabled,
        ai_denoise_status,
        ai_denoise_model_installed: core.ai_denoise_model.path().is_some(),
        lens_profile: recipe.lens_profile,
        lens_ca: recipe.lens_ca,
        lens_builtin: recipe.lens_builtin,
        defringe_purple: (recipe.effects.defringe[0] * 20.0).round(),
        defringe_green: (recipe.effects.defringe[1] * 20.0).round(),
        upright_mode,
        upright_running: core.document.upright.is_running(),
        constrain_crop: recipe.constrain_crop,
        vignette_style,
        vignette_roundness: (recipe.effects.vignette_roundness * 100.0).round(),
        vignette_highlights: (recipe.effects.vignette_highlights * 100.0).round(),
        negative_enabled: recipe.negative.is_some(),
        negative_film,
        panel_enabled,
        vectorscope_shown: core.preview.vectorscope_shown,
        curve_histogram_shown: core.preview.curve_histogram_shown,
        zoom_on: core.preview.zoom.on,
        zoom_level: core.preview.zoom.level,
        zoom_pan: core.preview.zoom.pan,
        zoom_label: zoom_label(core.preview.zoom.on, core.preview.zoom.level),
        can_undo: core.can_undo_core(),
        can_redo: core.can_redo_core(),
    }
}

pub(crate) fn build_develop_sidebar_snapshot(core: &AppCore) -> DevelopSidebarSnapshotDto {
    let groups = rawmakase_app::app::presets::data::preset_groups(
        &core.presets.library,
        &core.presets.filter,
        core.presets.layout(),
        |_, p| !core.presets.layout().hidden.contains(&p.id),
    );
    let mut presets = Vec::new();
    for g in &groups {
        for &(idx, ref display_name) in &g.presets {
            if let Some(p) = core.presets.library.presets.get(idx) {
                presets.push(PresetItemDto {
                    id: p.id.clone(),
                    name: display_name.clone(),
                    group: g.name.clone(),
                    favorite: core.presets.favorites().contains(&p.id),
                    compatible: core.presets.issue(idx).is_none(),
                    selected: core.presets.selected == p.id,
                });
            }
        }
    }

    let matrix = core
        .document
        .metadata
        .as_ref()
        .is_some_and(|m| !m.is_rendered());
    let current_prof = core.document.edit.recipe().profile.as_ref();
    let sections = looks_data::sections(
        &core.document.profiles,
        &core.document.profile_groups,
        &core.profile_menu,
        matrix,
        current_prof,
        &core.looks.filter,
    );
    let mut looks = Vec::new();
    for sec in &sections {
        for tile in &sec.tiles {
            let profile_index = tile.profile.as_ref().and_then(|tp| {
                core.document
                    .profiles
                    .iter()
                    .position(|p| Arc::ptr_eq(p, tp) || p.name == tp.name)
            });
            let selected = match (&tile.profile, current_prof) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.name == b.name,
                _ => false,
            };
            looks.push(LookItemDto {
                key: tile.key.clone(),
                title: tile.title.clone(),
                section: sec.name.clone(),
                profile_index,
                selected,
            });
        }
    }

    let snapshots = core
        .document
        .snapshots
        .list
        .iter()
        .map(|s| SnapshotItemDto {
            id: s.id,
            name: s.name.clone(),
        })
        .collect();

    let hist = core.document.edit.history();
    let (rows, current_idx) = hist.steps();
    let mut history = Vec::with_capacity(rows.len() + 1);
    history.push(HistoryItemDto {
        index: 0,
        name: "Original".to_string(),
        value: String::new(),
        current: current_idx == 0,
    });
    for (i, row) in rows.iter().enumerate() {
        let step = row.step();
        history.push(HistoryItemDto {
            index: i + 1,
            name: step.name.clone(),
            value: step.value.clone(),
            current: current_idx == i + 1,
        });
    }

    DevelopSidebarSnapshotDto {
        active_tab: develop_tab_name(core.panels.develop_tab),
        preset_filter: core.presets.filter.clone(),
        look_filter: core.looks.filter.clone(),
        presets,
        looks,
        snapshots,
        history,
    }
}

fn fill_sdr_histogram(h: &Histogram, out: &mut RmHistogramData) {
    out.r = h.bins[0];
    out.g = h.bins[1];
    out.b = h.bins[2];
    for i in 0..256 {
        out.luma[i] =
            ((h.bins[0][i] as u64 * 2126 + h.bins[1][i] as u64 * 7152 + h.bins[2][i] as u64 * 722)
                / 10_000) as u32;
    }
    out.shadow_clip = h.clipped.shadows.iter().any(|&c| c > 0);
    out.highlight_clip = h.clipped.highlights.iter().any(|&c| c > 0);
}

/// Fills POD [`RmHistogramData`] with SDR bins and (when HDR is active and
/// measured) HDR extended-range bins and headroom stops.
pub(crate) fn build_histogram_data(core: &mut AppCore) -> RmHistogramData {
    let mut out = RmHistogramData {
        revision: core.preview.histogram_revision,
        ..Default::default()
    };
    let recipe = core.document.edit.recipe().clone();
    if recipe.hdr.enabled
        && !core.preview.sdr_preview
        && let Some(image) = core.document.full().cloned()
    {
        let ai = core.shown_ai_source_core(&image, &recipe.ai_denoise);
        let key = hdr_histogram::Key::new(&image, &recipe, ai.as_ref());
        let measured = match core.hdr_histogram.shown(&key) {
            hdr_histogram::Shown::Current(m) | hdr_histogram::Shown::Earlier(m) => {
                Some(&m.histogram)
            }
            _ => None,
        };
        if let Some(hdr) = measured {
            out.r = hdr.sdr[0];
            out.g = hdr.sdr[1];
            out.b = hdr.sdr[2];
            for i in 0..256 {
                out.luma[i] = ((hdr.sdr[0][i] as u64 * 2126
                    + hdr.sdr[1][i] as u64 * 7152
                    + hdr.sdr[2][i] as u64 * 722)
                    / 10_000) as u32;
            }
            out.hdr_r = hdr.hdr[0];
            out.hdr_g = hdr.hdr[1];
            out.hdr_b = hdr.hdr[2];
            for i in 0..256 {
                out.hdr_luma[i] = ((hdr.hdr[0][i] as u64 * 2126
                    + hdr.hdr[1][i] as u64 * 7152
                    + hdr.hdr[2][i] as u64 * 722)
                    / 10_000) as u32;
            }
            let stops = hdr.limit.clamp(
                *rawmakase_app::model::hdr::LIMIT_RANGE.start(),
                *rawmakase_app::model::hdr::LIMIT_RANGE.end(),
            );
            out.hdr_stops = stops;
            out.hdr_bins = ((stops * HDR_BINS_PER_STOP as f32).ceil() as u32).min(256);
            out.hdr_headroom_stops = if core.preview.hdr_potential > 1.05 {
                core.preview.hdr_headroom.max(1.0).log2()
            } else {
                0.0
            };
            out.hdr_active = true;
            out.shadow_clip = hdr.shadows.iter().any(|&c| c > 0);
            out.highlight_clip = hdr.at_limit.iter().any(|&c| c > 0)
                || hdr.above(out.hdr_headroom_stops).iter().any(|&c| c > 0);
            return out;
        }
    }
    fill_sdr_histogram(&core.preview.histogram, &mut out);
    out
}

/// Fills POD [`RmHistogramData`] for the Tone Curve panel's input histogram
/// (falling back to Develop's SDR histogram until the worker finishes).
pub(crate) fn build_curve_histogram_data(core: &mut AppCore) -> RmHistogramData {
    let mut out = RmHistogramData {
        revision: core.preview.histogram_revision,
        ..Default::default()
    };
    if core.preview.curve_histogram_shown
        && let Some(image) = core.document.full().cloned()
    {
        let recipe = core.document.edit.recipe().clone();
        let ai = core.shown_ai_source_core(&image, &recipe.ai_denoise);
        let key =
            rawmakase_app::app::develop::curve_histogram::Key::new(&image, &recipe, ai.as_ref());
        if let Some(h) = core.curve_histogram.shown(key, image) {
            fill_sdr_histogram(h, &mut out);
            return out;
        }
    }
    fill_sdr_histogram(&core.preview.histogram, &mut out);
    out
}

/// Renders the latest Rec. 709 [`Vectorscope`] into a 256×256 RGBA8 buffer with
/// dark graticule rings, crosshairs, skin-tone line, and chroma trace.
pub(crate) fn render_vectorscope_rgba8(core: &mut AppCore) -> Option<Arc<OwnedPixels>> {
    if !core.preview.vectorscope_shown {
        return None;
    }
    let image = core.document.full()?.clone();
    let recipe = core.document.edit.recipe().clone();
    let ai = core.shown_ai_source_core(&image, &recipe.ai_denoise);
    let key = match &core.preview.scope_frame {
        Some(frame) => rawmakase_app::app::develop::vectorscope::Key::of_frame(frame),
        None => rawmakase_app::app::develop::vectorscope::Key::new(&image, &recipe, ai.as_ref()),
    };
    let measured = core.vectorscope.shown(Some((key, image)))?;
    let scope: &Vectorscope = measured.scope();
    let n = VECTORSCOPE_CELLS;
    let cells = scope.cells();
    let max_val = cells.iter().copied().fold(0.0f32, f32::max).max(1e-5);
    let mut rgba = vec![0u8; n * n * 4];
    let half = (n as f32) * 0.5;
    for y in 0..n {
        let cr = 0.5 - (y as f32 + 0.5) / (n as f32);
        for x in 0..n {
            let cb = (x as f32 + 0.5) / (n as f32) - 0.5;
            let r_dist = cb.hypot(cr);
            let idx = (y * n + x) * 4;
            if r_dist > 0.495 {
                // Transparent outside the circular graticule.
                rgba[idx] = 20;
                rgba[idx + 1] = 20;
                rgba[idx + 2] = 20;
                rgba[idx + 3] = 0;
                continue;
            }
            // Dark recessed well background + subtle graticule rings & axes.
            let mut bg = 20.0f32;
            if (r_dist - 0.485).abs() < 0.006
                || (r_dist - 0.36).abs() < 0.004
                || (r_dist - 0.24).abs() < 0.004
                || (r_dist - 0.12).abs() < 0.004
                || cb.abs() < 0.003
                || cr.abs() < 0.003
            {
                bg = 48.0;
            }
            // Skin-tone I-line (~123° in Cb/Cr space).
            let dx = x as f32 - half;
            let dy = half - y as f32;
            let angle = dy.atan2(dx).to_degrees().rem_euclid(360.0);
            if r_dist > 0.02 && (angle - 123.0).abs() < 1.2 {
                bg = bg.max(66.0);
            }
            let density = cells[y * n + x];
            if density > 0.0 {
                let t = ((density / max_val).ln_1p() / 1.0f32.ln_1p())
                    .powf(0.45)
                    .clamp(0.0, 1.0);
                // Recover approximate sRGB hue for (Cb, Cr) at mid-luma Y'=0.58.
                let y_luma = 0.58f32;
                let r_c = (y_luma + 1.5748 * cr).clamp(0.0, 1.0);
                let g_c = (y_luma - 0.1873 * cb - 0.4681 * cr).clamp(0.0, 1.0);
                let b_c = (y_luma + 1.8556 * cb).clamp(0.0, 1.0);
                rgba[idx] = (bg * (1.0 - t) + r_c * 255.0 * t).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (bg * (1.0 - t) + g_c * 255.0 * t).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (bg * (1.0 - t) + b_c * 255.0 * t).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = 255;
            } else {
                let b = bg as u8;
                rgba[idx] = b;
                rgba[idx + 1] = b;
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }
    }
    Some(OwnedPixels::from_rgba8(
        n as u32,
        n as u32,
        rgba,
        measured.attempt(),
    ))
}
