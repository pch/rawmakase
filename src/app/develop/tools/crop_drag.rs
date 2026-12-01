//! A drag on the Crop tool's photo. Which handle a press takes and the crop a drag
//! makes are [`crate::edit_session::crop`]'s; how near a handle a press must be is
//! the desktop's, in points (docs/transform.md#crop-and-straighten).
pub(in crate::app) use crate::edit_session::crop::{CropDrag, Handle};

/// Farthest from a handle, in points, that a press still takes it rather than the crop.
pub(in crate::app) const HANDLE_REACH: f32 = 25.;
