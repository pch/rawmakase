//! Window-free worker payload types for Edit In external editor workflows.
use crate::storage::{Identity, Stamp};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a changed file must stay as it is before it is read, so one the
/// editor is still writing is not.
pub const SETTLE: Duration = Duration::from_millis(300);

/// What the import worker sends back: the file added (for a copy, where it
/// was published) and whether the catalog added it (false when it had it
/// already), or why not.
pub struct Added {
    pub generation: u64,
    pub result: Result<(PathBuf, bool), String>,
}

/// What a look at a file sent out found.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// It can't be read: moved or deleted.
    Gone,
    /// As it was taken up last.
    Same,
    /// Changed, with this size and modification time, and not settled yet.
    Changing(Stamp),
    /// Changed and settled: the version it is now.
    Settled(Identity),
}

/// What the look worker sends back: each file looked at, what it found and
/// when the look started.
pub struct Looked {
    /// Each file, the change it was looked at for (`Sent::announced`), and
    /// what the look found.
    pub looks: Vec<(PathBuf, u64, Look)>,
    pub at: Instant,
}

/// What the launching worker sends back for `file`'s launch `launch`.
pub struct Launched {
    pub file: PathBuf,
    pub launch: u64,
    pub program: String,
    pub result: Result<(), String>,
}
