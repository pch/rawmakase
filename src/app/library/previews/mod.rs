//! Bounded, asynchronous disk-cache work and its UI progress: the thumbnail workers
//! (`thumbnails`), the edited-preview scheduler (`edits`), what an edited preview is
//! rendered from (`source`) and how (`render`), and the progress line (`progress`).
pub(in crate::app) use rawmakase_app::app::library::previews::edits;
pub(in crate::app::library) use rawmakase_app::app::library::previews::progress;
pub(in crate::app::library) mod progress_ui;
pub(in crate::app) use edits::Pace;
#[cfg(test)]
pub(in crate::app) use edits::Sent;
#[cfg(test)]
pub(in crate::app::library) use edits::{EditJob, EditQueue, EditResult};
#[cfg(test)]
pub(in crate::app::library) use rawmakase_app::app::library::previews::render;
pub(in crate::app) use rawmakase_app::app::library::previews::source;
#[cfg(test)]
pub(in crate::app::library) use rawmakase_app::app::library::previews::thumbnails;
pub(in crate::app) use source::{EditSource, PreviewAi, PreviewDefaults};
#[cfg(test)]
pub(in crate::app::library) use thumbnails::PreviewResult;

#[cfg(test)]
pub(super) mod tests;
