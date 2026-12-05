//! Serializable JSON DTOs crossing the Swift/Rust FFI boundary for low-frequency
//! workspace, Library row, menu, and host-dialog snapshots.
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::driver;
use rawmakase_app::app::shell::host::{DialogOrigin, HostDialogResult, HostRequest};
use rawmakase_app::platform::menu::{Action, KeyEquivalent};
use rawmakase_app::session::Module;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize)]
pub(crate) struct WorkspaceSnapshotDto {
    pub(crate) module: &'static str,
    pub(crate) has_catalog: bool,
    pub(crate) catalog_name: String,
    pub(crate) catalog_path: Option<String>,
    pub(crate) catalog_generation: u64,
    pub(crate) visible_count: u64,
    pub(crate) selected_photo_id: Option<i64>,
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

#[derive(Serialize)]
pub(crate) struct ParamSliderDto {
    pub(crate) value: f32,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) default_value: f32,
    pub(crate) text: String,
    pub(crate) unit: &'static str,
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
    pub(crate) selected: bool,
    pub(crate) has_edits: bool,
    pub(crate) missing: bool,
}

#[derive(Serialize)]
pub(crate) struct LibraryRangeDto {
    pub(crate) total: u64,
    pub(crate) offset: u64,
    pub(crate) items: Vec<LibraryPhotoRowDto>,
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

pub(crate) fn build_workspace_snapshot(core: &AppCore) -> WorkspaceSnapshotDto {
    let has_catalog = core.library.is_some();
    let catalog_name = core
        .library
        .as_ref()
        .map(|l| l.session.catalog().location().name())
        .unwrap_or_default();
    let visible_count = core.library.as_ref().map_or(0, |l| l.shown_count() as u64);
    let selected_photo_id = core
        .library
        .as_ref()
        .and_then(|l| l.selected())
        .map(|id| id.0);
    let waits_for = {
        let mut_unused = driver::WORK.iter().find_map(|row| {
            row.core
                .then(|| core.core_closing_label(row.kind))
                .flatten()
        });
        mut_unused.map(|cow| cow.into_owned())
    };
    let catalog_path = core.library.as_ref().map(|l| {
        let rawmakase_app::catalog::CatalogLocation::File(path) = l.session.catalog().location();
        path.to_string_lossy().into_owned()
    });
    let catalog_generation = core.library.as_ref().map_or(0, |l| l.session.generation());
    let recipe = core.document.edit.recipe();
    let meta = core.document.metadata.as_ref();
    let is_rendered = meta.is_some_and(|m| m.is_rendered());
    let default_recipe = rawmakase_app::model::recipe::Recipe::default();
    let slider_for = |id: rawmakase_app::model::params::ParameterId| -> ParamSliderDto {
        let resolved = id.for_photo(meta);
        let d = resolved.descriptor();
        let raw = resolved.value(recipe);
        let unit = if resolved == rawmakase_app::model::params::ParameterId::Temperature {
            " K"
        } else {
            ""
        };
        ParamSliderDto {
            value: resolved.shown(raw) as f32,
            min: resolved.shown(*d.interactive.start()) as f32,
            max: resolved.shown(*d.interactive.end()) as f32,
            default_value: resolved.shown(resolved.value(&default_recipe)) as f32,
            text: resolved.text(raw),
            unit,
        }
    };
    let exposure_slider = slider_for(rawmakase_app::model::params::ParameterId::Exposure);
    let temperature_slider = slider_for(rawmakase_app::model::params::ParameterId::Temperature);
    let tint_slider = slider_for(rawmakase_app::model::params::ParameterId::Tint);
    let contrast_slider = slider_for(rawmakase_app::model::params::ParameterId::Contrast);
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
    let develop_error = core.document.failed.clone().or_else(|| {
        core.preview
            .failed
            .then(|| "Preview render failed".to_string())
    });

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
        selected_photo_id,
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
            error: develop_error,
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
            can_undo: core.can_undo_core(),
            can_redo: core.can_redo_core(),
            dirty: core.document.edit.save_state().needs_save(),
        },
    }
}
