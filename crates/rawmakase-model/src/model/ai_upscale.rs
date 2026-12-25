//! AI Upscale, a Detail setting: whether the photo renders from a 2× neural upscale
//! of its decoded image before geometry and tone. The upscaled pixels themselves are
//! not part of the edit: every edit renders with the installed model.
use serde::{Deserialize, Serialize};

/// AI Upscale's switch: non-destructive 2× upscaling, mutually exclusive with
/// [`crate::model::ai_denoise::AiDenoise`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiUpscale {
    pub enabled: bool,
}

impl AiUpscale {
    /// Off: not saved, so releases that predate it read the recipe unchanged.
    pub fn is_default(&self) -> bool {
        !self.enabled
    }
    /// Whether rendering needs the 2× upscaled base image.
    pub fn renders(&self) -> bool {
        self.enabled
    }
}
