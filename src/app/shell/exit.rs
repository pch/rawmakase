//! Quitting, however it happens: delegates to the canonical
//! [`rawmakase_app::app::driver::exit`] / [`rawmakase_app::app::driver::exit_by`]
//! sequence (`docs/shutdown.md`).
use crate::app::{Editor, task};
use rawmakase_app::app::driver;
#[cfg(test)]
use std::time::Instant;

impl Editor {
    /// Quit on macOS closes the window without a close request, so the close
    /// guard never sees it: the edit and the place in the catalog are saved here
    /// too. After a window close the guard has already flushed, and this finds
    /// nothing to do. Then the workers that write or hold the GPU are stopped and
    /// waited for, before eframe drops the device. A close the guard let through
    /// keeps the deadline it started with its save.
    pub(in crate::app) fn exit(&mut self) -> task::Waited {
        driver::exit(self)
    }
    /// The exit sequence, with `deadline` for all of it.
    #[cfg(test)]
    pub(in crate::app) fn exit_within(&mut self, deadline: std::time::Duration) -> task::Waited {
        driver::exit_by(self, Instant::now() + deadline)
    }
    /// The exit sequence, done by `until`. The workers wind down while the edit saves.
    ///
    /// Hosts invoke this (or [`Self::exit`]) before tearing down the GPU device.
    #[cfg(test)]
    pub(in crate::app) fn exit_by(&mut self, until: Instant) -> task::Waited {
        driver::exit_by(self, until)
    }
    /// Cancels every core and frontend job in progress (used by exit tests).
    #[cfg(test)]
    fn cancel_jobs(&mut self) {
        use rawmakase_app::app::driver::FrontendHost;
        self.core.cancel_core_jobs();
        FrontendHost::cancel_frontend_jobs(self);
    }
}

#[cfg(test)]
#[path = "exit_editor_tests.rs"]
mod editor_tests;
