//! Delegates the work table and policy queries to the single canonical
//! [`rawmakase_app::app::driver::WORK`] table via `Editor: FrontendHost`.
use crate::app::Editor;
use crate::app::shell::messages::Work;
use rawmakase_app::app::driver;
use std::borrow::Cow;

pub(in crate::app) use crate::app::work_core::{
    AUTO_SYNC, FILE_CHANGE, FOLDER_CHANGE, Kind, OUTPUT, SENDING, SIDECAR_SAVE,
};
#[cfg(test)]
pub(in crate::app) use rawmakase_app::app::driver::WORK;

impl Editor {
    /// The work closing waits for, as the close guard names it: closing would cut
    /// it off, and nothing can be saved in its place.
    pub(in crate::app) fn closing_waits_for(&self) -> Option<Cow<'static, str>> {
        driver::closing_waits_for(self)
    }
    /// Whether any UI-only work row (Export, Merge to HDR, Merge to Panorama)
    /// is running that slows Library edited previews.
    pub(in crate::app) fn ui_work_slows_previews(&self) -> bool {
        driver::ui_work_slows_previews(self)
    }
    /// What the user started that is still running and has no place of its own
    /// that says so, in the table's order.
    pub(in crate::app) fn running_work(&self) -> Vec<Work> {
        driver::running_work(self)
    }
    /// Whether heavier file reading runs, which the checksum reader pauses for.
    pub(in crate::app) fn work_pauses_checksums(&self) -> bool {
        driver::work_pauses_checksums(self)
    }
}

/// The kinds of work quitting stops, in order.
#[cfg(test)]
pub(in crate::app) fn stopped() -> Vec<Kind> {
    driver::stopped_kinds()
}

#[cfg(test)]
#[path = "work_editor_tests.rs"]
mod editor_tests;
