//! Where a developer's stage tap writes the global tone rule's diagnostics
//! ([`render_stage_dumping_rule`](super::quality::render_stage_dumping_rule)):
//! each curve the rule builds appends its statistics and table to the path as a
//! JSON line, the map it read goes to `<path>.map`, and the scene tone stage's
//! white curve and measures to `<path>.white` and `<path>.measures`
//! (`scripts/corpus/scene-tone-rule.py taps` trains on them). The path is the
//! caller's, given for one render, which holds it while it runs: only one tap
//! run dumps at a time. Another render in the same process while it runs
//! (none does in the command line) would write its diagnostics there too.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};

/// The path of the tap run under way, if one is dumping.
static DUMPING: RwLock<Option<PathBuf>> = RwLock::new(None);
/// Taken by a tap run for as long as it dumps, so two never write at once.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Runs `render` with the rule's diagnostics written under `path`.
pub(super) fn dumping<T>(path: &Path, render: impl FnOnce() -> T) -> T {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            *DUMPING.write().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
    *DUMPING.write().unwrap_or_else(PoisonError::into_inner) = Some(path.to_path_buf());
    let _clear = Clear;
    render()
}

/// The path diagnostics go under, while a tap run is dumping.
pub(super) fn path() -> Option<String> {
    DUMPING
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|p| p.display().to_string())
}
