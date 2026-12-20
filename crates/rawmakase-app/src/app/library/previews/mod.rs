//! Headless `app/library/previews` modules extracted into `rawmakase-app`.

pub mod edits;
pub mod progress;
pub mod render;
pub mod source;
pub mod thumbnails;

/// An older preview made without a catalog orientation is valid only when the
/// file already gave the same result. Older builds missed camera reflections
/// and read rendered-file crops in the wrong frame for non-upright EXIF.
/// Check on a worker, only after finding an old cache entry.
pub(super) fn matches_file(
    path: &std::path::Path,
    target: crate::model::orientation::Orientation,
) -> bool {
    !target.mirrored
        && (target.turns == 0 || crate::photo::source(path).is_raw())
        && crate::photo::source_orientation(path) == Some(target.exif())
}
