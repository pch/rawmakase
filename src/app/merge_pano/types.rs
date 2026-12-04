//! Window-free worker payload types for Merge to Panorama.
use crate::merge_hdr::Published;
use crate::merge_pano::Solved;
use rawmakase_pano::{Picture, Projection, Thumbnail};

/// What the window's solve found: the solve, and each place's thumbnail.
pub(crate) struct Found {
    pub(super) solved: Solved,
    pub(super) frames: Vec<Option<Thumbnail>>,
}

/// What the solve's, the stitch's and the import's workers send back.
pub(crate) enum Done {
    Solved {
        generation: u64,
        result: Result<Box<Found>, String>,
    },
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
    Drawn {
        generation: u64,
        /// The canvas it was stitched for.
        projection: Projection,
        canvas: [u64; 2],
        picture: Option<Box<Picture>>,
    },
}
