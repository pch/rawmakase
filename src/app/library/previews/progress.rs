//! The Library's progress state for preview work.
use super::thumbnails::PreviewResult;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(in crate::app::library) struct Progress {
    pub(super) total: usize,
    pub(super) completed: usize,
    /// Files no preview could be made of: neither their embedded one nor,
    /// for those developed in its place, a render.
    pub(super) failed: HashSet<PathBuf>,
    pub(super) cache_error: Option<String>,
}

impl Progress {
    pub(crate) fn queued(&mut self) {
        if self.completed == self.total {
            *self = Self::default();
        }
        self.total += 1;
    }

    pub(crate) fn finish(&mut self, result: &PreviewResult) {
        self.completed += 1;
        if result.image.is_none() && !result.skipped {
            self.failed.insert(result.path.clone());
        }
        if let Some(error) = &result.cache_error {
            self.cache_error = Some(error.clone());
        }
    }

    /// The file at `path` is being developed in place of its embedded
    /// preview, so it is not unavailable unless that fails too.
    pub(crate) fn developing(&mut self, path: &Path) {
        self.failed.remove(path);
    }
    /// A preview of the file at `path` is shown, if not its embedded one.
    pub(crate) fn shown(&mut self, path: &Path) {
        self.failed.remove(path);
    }
    /// Developing the file at `path` in place of its embedded preview failed.
    pub(crate) fn not_developed(&mut self, path: &Path) {
        self.failed.insert(path.to_path_buf());
    }

    /// A preview could not be kept in the cache.
    pub(crate) fn cache_failed(&mut self, error: String) {
        self.cache_error = Some(error);
    }

    /// Worth a status line: still working, or something could not be prepared.
    pub(crate) fn active(&self) -> bool {
        self.completed < self.total || !self.failed.is_empty() || self.cache_error.is_some()
    }
}
