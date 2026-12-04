//! Window-free worker payload types for Preferences > Raw Defaults profile
//! discovery (`Event::RawDefaultProfiles`).
use crate::camera_profiles::{CameraProfile, Groups};
use std::sync::Arc;

/// Which camera picker in Preferences > Raw Defaults a profile listing belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum ProfileSlotKind {
    CameraOverride,
    PictureStyle,
}

/// Compatible camera profiles discovered on a worker thread for one camera.
#[derive(Clone)]
pub(in crate::app) struct CameraProfiles {
    /// Normalized camera make (e.g. `"Nikon"`), used for curated picture style suggestions.
    pub(in crate::app) make: String,
    /// Deduplicated profiles compatible with the camera, excluding `Camera Look (fitted)`.
    pub(in crate::app) profiles: Vec<Arc<CameraProfile>>,
    /// Profile menu grouping and titles returned by [`crate::camera_profiles::ProfileLibrary::listed`].
    pub(in crate::app) groups: Groups,
}

/// Worker result for `Event::RawDefaultProfiles`.
pub(crate) struct ListedCameraProfiles {
    pub(in crate::app) slot: ProfileSlotKind,
    pub(in crate::app) generation: u64,
    pub(in crate::app) camera: String,
    pub(in crate::app) fingerprint: String,
    pub(in crate::app) result: Option<CameraProfiles>,
}
