//! Window-free worker payload types for Merge to HDR.
use crate::merge_hdr::Published;

/// What the merge's and the import's workers send back.
pub(crate) enum Done {
    Merged {
        generation: u64,
        result: Result<Box<Published>, String>,
        cancelled: bool,
    },
    Added {
        generation: u64,
        /// False when the catalog had the DNG already.
        result: Result<bool, String>,
    },
}
