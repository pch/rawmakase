//! Typed application results. Transports choose how to encode these snapshots.
use super::output::OutputState;
use crate::app::library::place::ListedCollection;
use crate::app::presets::data::AppliedPreset;
use crate::catalog::PhotoId;
use crate::color::curve::ToneCurve;
use crate::session::PanelLayout;
use serde::Serialize;
use std::collections::BTreeMap;

/// The fields a change set, as they are after it: a field not asked about,
/// the private note above all, is never read back to the client.
#[derive(Debug, Serialize)]
pub struct PhotoText {
    pub id: PhotoId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct State {
    pub protocol: u32,
    pub message: String,
    pub mode: &'static str,
    pub photo: Option<String>,
    pub photo_id: Option<PhotoId>,
    pub generation: u64,
    pub revision: u64,
    pub loaded: bool,
    /// The photo Develop could not open: it will not load, so a client waiting
    /// for `loaded` stops.
    pub open_failed: Option<PhotoId>,
    /// Why it could not be opened, kept while `message` moves on.
    pub open_error: Option<String>,
    pub busy: bool,
    pub modal: bool,
    pub black_and_white: bool,
    pub mixer_channel: &'static str,
    /// The develop preset last applied to the open photo, as the Presets panel names it.
    pub preset: Option<String>,
    /// The open photo's camera profile, as the Develop Profile menu names it
    /// (`"Default (camera matrix)"` when none is chosen on a RAW); `null` when
    /// no photo is open in Develop.
    pub profile: Option<String>,
    /// The open photo's Profile Amount in displayed percent (0–200), when the
    /// current profile supports Amount; `null` otherwise or when no photo is open.
    pub profile_amount: Option<f64>,
    pub values: BTreeMap<String, f64>,
    /// Current crop rectangle `[left, top, right, bottom]` in normalized
    /// coordinates of the straightened photo (usually 0–1; an imported
    /// Lightroom crop that reaches past the frame can lie in −1…2), or `None`
    /// outside Develop.
    pub crop: Option<[f32; 4]>,
    pub masks: Vec<MaskState>,
    pub tone_curve: Curves,
    pub selected_mask: Option<usize>,
    pub exporting: bool,
    /// Previews being built: how many are done of how many queued.
    pub building_previews: Option<BuildProgress>,
    pub auto_running: bool,
    /// Whether an AI mask selection (Select Subject, Sky, Background, etc.) is
    /// currently running.
    pub selection_running: bool,
    /// Why `preview` and `export` would answer `not_ready` now: the open
    /// photo's edit isn't final yet.
    pub output_waits: Option<&'static str>,
    pub treatment_pending: bool,
    pub save_state: &'static str,
    /// Which of the open module's panels show: `left`, `right` and `filmstrip`,
    /// each `shown` or `hidden`; all hidden while the chrome is.
    pub panels: PanelLayout,
    /// Whether the whole-window mode hides the chrome: `shown` or `hidden`.
    pub chrome: &'static str,
}
#[derive(Debug, Serialize)]
pub struct BuildProgress {
    pub done: usize,
    pub total: usize,
}
#[derive(Debug, Serialize)]
pub struct MaskState {
    pub index: usize,
    pub name: String,
    pub hidden: bool,
    pub invert: bool,
    pub components: Vec<MaskComponentState>,
    /// What `temperature` and `tint` in `values` are: `relative` to the photo's, or the
    /// mask's own in `kelvin` and tint units ([`Parameter::kelvin_mask`]).
    pub white_balance: &'static str,
    pub values: BTreeMap<String, f32>,
}
#[derive(Debug, Serialize)]
pub struct MaskComponentState {
    pub index: usize,
    pub op: &'static str,
    pub kind: &'static str,
    pub invert: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub invert_after: bool,
}
/// Status of an asynchronous AI mask selection started by `create_mask` or
/// `add_mask_component`.
#[derive(Clone, Debug, Serialize)]
pub struct SelectionState {
    pub selection_id: u64,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Curves {
    pub rgb: ToneCurve,
    pub red: ToneCurve,
    pub green: ToneCurve,
    pub blue: ToneCurve,
}
#[derive(Debug, Serialize)]
pub struct Reply {
    pub state: State,
    pub result: Outcome,
    pub status: &'static str,
}
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Outcome {
    Empty,
    Capabilities(Capabilities),
    Photos {
        total: usize,
        offset: usize,
        photos: Vec<PhotoSummary>,
    },
    Search {
        query: String,
    },
    Collections {
        collections: Vec<ListedCollection>,
    },
    CreatedCollection {
        created: ListedCollection,
    },
    /// Photos added to a collection or taken out: how many were, beside
    /// those already in it or not in it.
    ChangedCollection {
        collection: ListedCollection,
        added: usize,
        removed: usize,
    },
    /// A photo's Title, Caption and Note after `set_photo_metadata`.
    PhotoText {
        photo: PhotoText,
    },
    Presets {
        presets: Vec<super::preset::PresetSummary>,
    },
    Preset {
        applied: AppliedPreset,
    },
    Profiles {
        profiles: Vec<super::profile::ProfileSummary>,
    },
    Profile {
        profile: super::profile::AppliedProfile,
    },
    Opened {
        opened: PhotoIdentity,
    },
    Saved {
        saved: bool,
    },
    Output(OutputState),
    /// A mask created, combined, inverted, or deleted, or an asynchronous AI
    /// selection started for one.
    Mask {
        #[serde(skip_serializing_if = "Option::is_none")]
        mask: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        component: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        selection_id: Option<u64>,
        status: &'static str,
    },
    /// Status of an asynchronous AI mask selection.
    Selection(SelectionState),
    /// Previews queued by `build_previews`; queueing is not building.
    Previews {
        queued: usize,
        skipped: usize,
    },
}
#[derive(Debug, Serialize)]
pub struct PhotoIdentity {
    pub id: PhotoId,
    pub filename: String,
    pub path: std::path::PathBuf,
}
#[derive(Debug, Serialize)]
pub struct PhotoSummary {
    #[serde(flatten)]
    pub identity: PhotoIdentity,
    pub rating: i32,
    pub flag: i32,
    pub label: String,
    /// The capture time the catalog holds, `2026-09-25T10:42:07`; empty when
    /// there is none.
    pub captured: String,
}
impl From<&crate::catalog::Photo> for PhotoIdentity {
    fn from(p: &crate::catalog::Photo) -> Self {
        Self {
            id: p.id,
            filename: p.filename.clone(),
            path: p.path.clone(),
        }
    }
}
impl From<&crate::catalog::Photo> for PhotoSummary {
    fn from(p: &crate::catalog::Photo) -> Self {
        Self {
            identity: p.into(),
            rating: p.rating,
            flag: p.flag,
            label: p.label.clone(),
            captured: p.captured.clone(),
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Capabilities {
    pub protocol: u32,
    pub actions: Vec<&'static str>,
    pub parameters: Vec<Parameter>,
    pub commands: &'static [&'static str],
    pub tone_curve: CurveCapabilities,
    pub crop: CropCapabilities,
    pub target_fields: &'static [&'static str],
    pub completion: &'static str,
    pub headless: bool,
}
#[derive(Debug, Serialize)]
pub struct CurveCapabilities {
    pub channels: [&'static str; 4],
    pub point_count: [usize; 2],
    /// Black to white.
    pub coordinate_range: [u8; 2],
    /// How far points can go above white, which shows in HDR edits.
    pub maximum: f32,
    pub minimum_input_spacing: f32,
    pub interpolation: &'static str,
}
#[derive(Debug, Serialize)]
pub struct CropCapabilities {
    pub format: &'static str,
    pub coordinate_range: [u8; 2],
    pub minimum_size: f32,
    pub modes: [&'static str; 3],
}
#[derive(Debug, Serialize)]
pub struct Parameter {
    pub name: String,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub mask: bool,
    pub mask_unit: &'static str,
    pub mask_min: f32,
    pub mask_max: f32,
    /// What replaces `mask_unit`, `mask_min` and `mask_max` on a mask whose
    /// [`MaskState::white_balance`] is `kelvin`, for the parameters that differ there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kelvin_mask: Option<ParameterRange>,
}
#[derive(Debug, Serialize)]
pub struct ParameterRange {
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
}
