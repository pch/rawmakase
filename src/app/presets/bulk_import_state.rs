//! Window-free progress state for background profile and preset imports.
use crate::app::shell::host::Wake;
use std::sync::Mutex;

/// What an import is doing, for the status line. Setting it wakes the interface,
/// so the status line follows without polling.
#[derive(Default)]
pub(in crate::app) struct ImportProgress {
    text: Mutex<String>,
    wake: Option<Wake>,
}

impl ImportProgress {
    pub(super) fn new(wake: Wake) -> Self {
        Self {
            text: Mutex::default(),
            wake: Some(wake),
        }
    }
    /// An import's progress, for tests that need one under way.
    #[cfg(test)]
    pub(in crate::app) fn for_test(wake: Wake) -> Self {
        Self::new(wake)
    }
    pub(super) fn set(&self, text: String) {
        *self
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = text;
        if let Some(wake) = &self.wake {
            wake();
        }
    }
    pub(in crate::app) fn text(&self) -> String {
        self.text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}
