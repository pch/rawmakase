//! Window-free worker payload types for Preferences > Raw Defaults profile
//! discovery (`Event::RawDefaultProfiles`).
use crate::camera_profiles::{CameraProfile, Groups};
use std::sync::Arc;

/// Which camera picker in Preferences > Raw Defaults a profile listing belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileSlotKind {
    CameraOverride,
    PictureStyle,
}

/// Compatible camera profiles discovered on a worker thread for one camera.
#[derive(Clone)]
pub struct CameraProfiles {
    /// Normalized camera make (e.g. `"Nikon"`), used for curated picture style suggestions.
    pub make: String,
    /// Deduplicated profiles compatible with the camera, excluding `Camera Look (fitted)`.
    pub profiles: Vec<Arc<CameraProfile>>,
    /// Profile menu grouping and titles returned by [`crate::camera_profiles::ProfileLibrary::listed`].
    pub groups: Groups,
}

/// Worker result for `Event::RawDefaultProfiles`.
pub struct ListedCameraProfiles {
    pub slot: ProfileSlotKind,
    pub generation: u64,
    pub camera: String,
    pub fingerprint: String,
    pub result: Option<CameraProfiles>,
}
