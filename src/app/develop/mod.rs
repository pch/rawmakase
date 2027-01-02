//! Develop: the open photo, its edit, its rendering and the views of it.
pub(crate) mod ai_denoise;
pub(crate) use rawmakase_app::app::develop::ai_denoise_state;
pub(crate) mod ai_upscale;
pub(crate) use rawmakase_app::app::develop::ai_upscale_state;
pub(in crate::app) mod auto;
pub(in crate::app) use rawmakase_app::app::develop::auto_kind;
pub(in crate::app) mod auto_sync;
pub(in crate::app) use rawmakase_app::app::develop::autosave;
#[cfg(test)]
mod autosave_editor_tests;
pub(in crate::app) mod before_after;
pub(in crate::app) mod camera_look;
pub(in crate::app) mod camera_thumbnail;
pub(in crate::app) use rawmakase_app::app::develop::clipping;
#[cfg(test)]
mod clipping_editor_tests;
pub(in crate::app) use rawmakase_app::app::develop::curve_histogram;
pub(in crate::app) use rawmakase_app::app::develop::depth_mask;
pub(in crate::app) use rawmakase_app::app::develop::document;
pub(in crate::app) mod editing;
pub(in crate::app) use rawmakase_app::app::develop::editing_core;
pub(in crate::app) use rawmakase_app::app::develop::film_dust;
pub(in crate::app) use rawmakase_app::app::develop::gestures;
pub(in crate::app) use rawmakase_app::app::develop::hdr_histogram;
mod hdr_histogram_editor;
pub(in crate::app) use rawmakase_app::app::develop::hdr_preview;
pub(in crate::app) use rawmakase_app::app::develop::lensfun;
#[cfg(test)]
mod lensfun_editor_tests;
pub(in crate::app) use rawmakase_app::app::develop::model_installer;
pub(in crate::app) mod negative;
#[cfg(test)]
pub(in crate::app) mod one_shot_worker_tests;
pub(in crate::app) use rawmakase_app::app::develop::ops;
pub(in crate::app) mod panels;
pub(in crate::app) mod peek;
pub(in crate::app) mod profile_download;
pub(in crate::app) use rawmakase_app::app::develop::profile_download_state;
pub(in crate::app) mod group_checklist;
pub(in crate::app) mod readout;
pub(in crate::app) mod reference;
pub(in crate::app) mod sample_points;
pub(in crate::app) mod settings_transfer;
pub(in crate::app) use rawmakase_app::app::develop::settings_transfer_state;
pub(in crate::app) use rawmakase_app::app::develop::stand_in;
mod stand_in_editor;
pub(in crate::app) mod state;
pub(in crate::app) mod sync_scope;
pub(in crate::app) use rawmakase_app::app::develop::step_name;
#[cfg(test)]
pub(in crate::app) mod step_name_tests;
pub(in crate::app) mod toolbar;
pub(in crate::app) mod tools;
pub(in crate::app) mod treatment;
pub(in crate::app) mod upright;
pub(in crate::app) use rawmakase_app::app::develop::vectorscope;
pub(in crate::app) mod vectorscope_editor;
pub(in crate::app) mod view_controls;
pub(in crate::app) mod viewport;
pub(in crate::app) mod workflow;
