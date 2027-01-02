//! What an edited preview is rendered from, and the tag it is kept under.
use crate::edits::Start;
use crate::model::orientation::Orientation;
use crate::model::recipe::Recipe;
use rawmakase_cancel::Cancel;
use std::{path::Path, sync::Arc};

/// What an edited preview is rendered from.
#[derive(Clone)]
pub enum EditSource {
    /// A saved RAWmakase recipe.
    Recipe(SavedRecipe),
    /// A saved RAWmakase recipe that can't be read, and why: its preview fails, as
    /// developing it would.
    Unreadable(String),
    /// Lightroom develop settings from an imported catalog, with the HDR-to-SDR
    /// rendition mode active when the preview was requested.
    Lightroom(
        String,
        Option<Orientation>,
        crate::model::hdr::SdrRenditionMode,
    ),
    /// No edit: the raw defaults, as Develop would open the photo.
    Defaults(PreviewDefaults, Option<Orientation>),
}
/// What a photo without an edit is previewed with: the raw defaults, and the
/// profile library they are resolved against
/// (`ProfileLibrary::fingerprint`), as the app last read it. Which
/// profile a default picks, and a photo without color data's fitted look,
/// depend on the library, so a preview made before profiles were imported or
/// removed is not found again under the same identity.
#[derive(Clone, Debug, Default)]
pub struct PreviewDefaults {
    pub develop: Arc<crate::raw_defaults::DevelopDefaults>,
    pub profiles: Arc<str>,
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
}
/// A saved recipe and what identifies it: a hash of its text in the catalog's
/// stored form, which names its profile and calibration by content. The same edit
/// therefore has the same identity whether it was read from the catalog or comes
/// from Develop, whatever order a stored row's keys are in.
#[derive(Clone)]
pub struct SavedRecipe {
    recipe: Arc<Recipe>,
    identity: u64,
    filters: Option<Arc<crate::develop::filters::ResolvedFilters>>,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
}

/// Whether a Lightroom develop settings Lua table turns High Dynamic Range on
/// (`HDREditMode = 1`). Fast substring check first so ordinary SDR edits never
/// pay parsing cost.
pub(crate) fn lightroom_has_hdr(text: &str) -> bool {
    if !text.contains("HDREditMode") {
        return false;
    }
    for (idx, _) in text.match_indices("HDREditMode") {
        let rest = text[idx + "HDREditMode".len()..].trim_start();
        // Match Lua / XML attribute (`HDREditMode = 1`, `crs:HDREditMode="1"`)
        // and XML child-element (`<crs:HDREditMode>1</crs:HDREditMode>`) forms.
        let Some(after_sep) = rest.strip_prefix('=').or_else(|| rest.strip_prefix('>')) else {
            continue;
        };
        let after = after_sep.trim_start();
        let decoded;
        let value = if after.starts_with('"') {
            // Decode quoted Lua/JSON string tokens (e.g. `HDREditMode = "\u0031"`)
            // the same way `lr_develop` decodes them.
            let mut end = None;
            let mut escaped = false;
            for (i, ch) in after.char_indices().skip(1) {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    end = Some(i + 1);
                    break;
                }
            }
            if let Some(end) = end
                && let Ok(s) = serde_json::from_str::<String>(&after[..end])
            {
                decoded = s;
                decoded.trim()
            } else {
                ""
            }
        } else {
            after
                .trim_start_matches('\'')
                .split(|c: char| !c.is_ascii_digit() && c != '.' && c != '+' && c != '-')
                .next()
                .unwrap_or("")
        };
        if value.parse::<f32>().is_ok_and(|v| v != 0.) {
            return true;
        }
    }
    false
}

impl EditSource {
    /// The source of a saved RAWmakase recipe.
    pub fn saved(recipe: Recipe) -> Self {
        Self::saved_with_filters(recipe, None)
    }
    /// The source of a saved RAWmakase recipe with captured resolved extension
    /// filters (`None` when the recipe uses no filters, preserving existing
    /// preview cache tags bit-identically).
    pub(crate) fn saved_with_filters(
        recipe: Recipe,
        filters: Option<&crate::app::extensions::filters::FilterHost>,
    ) -> Self {
        let resolved = if recipe.has_filters() {
            filters.map(|host| host.resolve(&recipe))
        } else {
            None
        };
        Self::saved_with_resolved(recipe, resolved)
    }
    /// The source of a saved RAWmakase recipe tagged with an already-resolved
    /// filter plan (captured when the Develop render ran, so a mid-render
    /// extension reload never tags old pixels under a new kernel's digest).
    pub(crate) fn saved_with_resolved(
        recipe: Recipe,
        filters: Option<Arc<crate::develop::filters::ResolvedFilters>>,
    ) -> Self {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        crate::model::stored_recipe::to_text(&recipe).hash(&mut h);
        let filters = if recipe.has_filters() { filters } else { None };
        Self::Recipe(SavedRecipe {
            recipe: Arc::new(recipe),
            identity: h.finish(),
            filters,
            sdr_rendition: crate::model::hdr::SdrRenditionMode::HdrOff,
        })
    }
    /// Sets the HDR-to-SDR rendition mode this preview renders and caches under.
    pub fn with_sdr_rendition(mut self, mode: crate::model::hdr::SdrRenditionMode) -> Self {
        match &mut self {
            Self::Recipe(saved) => saved.sdr_rendition = mode,
            Self::Lightroom(_, _, m) => *m = mode,
            Self::Defaults(defaults, _) => defaults.sdr_rendition = mode,
            Self::Unreadable(_) => {}
        }
        self
    }
    /// The HDR-to-SDR rendition mode this preview renders with.
    pub(crate) fn sdr_rendition(&self) -> crate::model::hdr::SdrRenditionMode {
        match self {
            Self::Recipe(saved) => saved.sdr_rendition,
            Self::Lightroom(_, _, mode) => *mode,
            Self::Defaults(defaults, _) => defaults.sdr_rendition,
            Self::Unreadable(_) => crate::model::hdr::SdrRenditionMode::HdrOff,
        }
    }
    /// Captured resolved extension filters for this edit, if any.
    pub(crate) fn resolved_filters(
        &self,
    ) -> Option<&Arc<crate::develop::filters::ResolvedFilters>> {
        match self {
            Self::Recipe(saved) => saved.filters.as_ref(),
            _ => None,
        }
    }
    /// The saved recipe this source holds, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn saved_recipe(&self) -> Option<&Recipe> {
        match self {
            Self::Recipe(saved) => Some(&saved.recipe),
            _ => None,
        }
    }
    /// The source of the edit the catalog's previews render a photo with.
    pub fn of(edit: crate::catalog::PreviewEdit) -> Option<Self> {
        Self::of_with_filters(edit, None)
    }
    /// Like [`Self::of`], attaching a resolved filter cache tag when `recipe.has_filters()`.
    pub(crate) fn of_with_filters(
        edit: crate::catalog::PreviewEdit,
        filters: Option<&crate::app::extensions::filters::FilterHost>,
    ) -> Option<Self> {
        use crate::catalog::PreviewEdit;
        match edit {
            PreviewEdit::Saved(Ok(recipe)) => Some(Self::saved_with_filters(*recipe, filters)),
            PreviewEdit::Saved(Err(why)) => Some(Self::Unreadable(why)),
            PreviewEdit::Lightroom(text, target) => Some(Self::Lightroom(
                text,
                target,
                crate::model::hdr::SdrRenditionMode::HdrOff,
            )),
            PreviewEdit::None => None,
        }
    }
    /// The recipe the photo at `path` is rendered with: its edit, or the defaults
    /// Develop would open it with (Adobe Default unless given), a fitted camera look
    /// included for a photo without color data.
    pub fn recipe(
        edit: Option<&Self>,
        m: &crate::camera_data::Metadata,
        path: &Path,
        libraries: &crate::libraries::Libraries,
        cancel: Cancel<'_>,
    ) -> anyhow::Result<Recipe> {
        let start = match edit {
            Some(Self::Recipe(saved)) => return Ok((*saved.recipe).clone()),
            Some(Self::Unreadable(why)) => anyhow::bail!("{why}"),
            Some(Self::Lightroom(text, target, _)) => Start::Lightroom(text.clone(), *target),
            Some(Self::Defaults(defaults, target)) => {
                Start::Defaults(defaults.develop.clone(), *target)
            }
            None => Start::AdobeDefault,
        };
        let (profiles, _) = libraries.profiles.installed(m);
        let profiles = crate::camera_look::with_default(
            path,
            &libraries.lenses,
            &libraries.fits,
            m,
            profiles,
            cancel,
        );
        Ok(start.resolve(m, &profiles)?.recipe)
    }
    /// Identifies this edit, developed by this build's RAW decoder
    /// (`raw::developed`) and, for a converted negative, its conversion
    /// ([`crate::develop::negatives_rendered`]), in the preview cache.
    pub fn tag(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self {
            Self::Recipe(saved) => {
                ("stored recipe", saved.identity).hash(&mut h);
                // Only a converted negative's: the rest keep their previews.
                if saved.recipe.negative.is_some() {
                    crate::develop::negatives_rendered().hash(&mut h);
                }
                if saved.recipe.infrared_dust.enabled {
                    crate::develop::retouch::infrared::rendered().hash(&mut h);
                }
                if saved.recipe.film_dust.enabled && saved.recipe.film_dust.asset.is_some() {
                    crate::develop::retouch::film_dust::rendered().hash(&mut h);
                }
                if let Some(filters) = &saved.filters {
                    ("extension filters", filters.cache_key()).hash(&mut h);
                }
                if saved.sdr_rendition != crate::model::hdr::SdrRenditionMode::HdrOff
                    && saved.recipe.as_rendered().hdr.is_active()
                {
                    ("sdr rendition", saved.sdr_rendition).hash(&mut h);
                }
            }
            Self::Unreadable(why) => ("unreadable", why).hash(&mut h),
            Self::Lightroom(text, _, mode) => {
                ("lightroom", text).hash(&mut h);
                if *mode != crate::model::hdr::SdrRenditionMode::HdrOff && lightroom_has_hdr(text) {
                    ("sdr rendition", mode).hash(&mut h);
                }
            }
            Self::Defaults(
                PreviewDefaults {
                    develop,
                    profiles,
                    sdr_rendition,
                },
                _,
            ) => {
                ("defaults", format!("{develop:?}"), profiles).hash(&mut h);
                if *sdr_rendition != crate::model::hdr::SdrRenditionMode::HdrOff
                    && defaults_may_enable_hdr(develop)
                {
                    ("sdr rendition", sdr_rendition).hash(&mut h);
                }
            }
        }
        if let Self::Lightroom(_, Some(target), _) | Self::Defaults(_, Some(target)) = self {
            target.hash(&mut h);
        }
        crate::raw::developed().hash(&mut h);
        format!("edit-{:016x}", h.finish())
    }
    /// Identifies this edit's Library preview in the preview cache: [`Self::tag`],
    /// how the preview is rendered (Develop's Fit path), so previews rendered
    /// another way are made again rather than shown beside new ones, and, for an
    /// edit with AI Denoise or AI Upscale, whether it shows the installed model's result.
    pub fn preview_tag(&self, ai: PreviewAi) -> String {
        if self.renders_ai_upscale() {
            self.preview_tag_of(ai, &crate::ai_upscale::model_tag())
        } else {
            self.preview_tag_of(ai, &crate::ai_denoise::model_tag())
        }
    }
    /// [`preview_tag`](Self::preview_tag) with AI Denoise's result from `model`.
    pub fn preview_tag_of(&self, ai: PreviewAi, model: &str) -> String {
        let tag = self.tag();
        match ai {
            PreviewAi::Off => format!("{tag}-fit"),
            // Not "-fit": before AI Denoise was told apart, Develop kept its renders
            // with the result under the edit's plain tag. They are not shown again.
            PreviewAi::Plain => format!("{tag}-fit-noai"),
            // The others keep theirs: an offline photo's couldn't be made again.
            PreviewAi::Finished if self.measures_ca_on_ai() => {
                let ca = crate::develop::ca_rendered_with_ai();
                format!("{tag}-fit-ai-{model}-{ca}")
            }
            PreviewAi::Finished => format!("{tag}-fit-ai-{model}"),
        }
    }
    /// The profile library this source's identity names, which a render must be
    /// resolved against to be kept under [`Self::tag`]: the defaults', as the
    /// app last read it. A saved or Lightroom edit names its profile itself.
    pub fn profile_library(&self) -> Option<&str> {
        match self {
            Self::Defaults(defaults, _) => Some(&defaults.profiles),
            Self::Recipe(_) | Self::Unreadable(_) | Self::Lightroom(..) => None,
        }
    }
    /// Whether this edit renders AI Denoise or AI Upscale, as far as the
    /// Library tells without opening the file: a RAWmakase edit with either on.
    /// A Lightroom edit or the defaults render without it here, as they did before.
    pub fn renders_ai(&self) -> bool {
        self.renders_ai_denoise() || self.renders_ai_upscale()
    }
    /// Whether this edit renders AI Denoise.
    pub fn renders_ai_denoise(&self) -> bool {
        matches!(self, Self::Recipe(saved) if saved.recipe.as_rendered().ai_denoise.renders())
    }
    /// Whether Remove Chromatic Aberration measures AI Denoise's result for this edit.
    fn measures_ca_on_ai(&self) -> bool {
        matches!(self, Self::Recipe(saved) if saved.recipe.as_rendered().lens_ca)
            && self.renders_ai_denoise()
    }
    /// Whether this edit renders AI Upscale.
    pub fn renders_ai_upscale(&self) -> bool {
        matches!(self, Self::Recipe(saved) if saved.recipe.as_rendered().ai_upscale.renders())
    }
}

/// Whether `defaults` might turn High Dynamic Range on for an unedited photo
/// (because the master or an override chooses a user preset). Built-in raw
/// defaults (Adobe, RAWmakase, Camera Settings, Profiles) leave HDR off, so
/// ordinary unedited photos never invalidate when toggling SDR rendition mode.
pub(crate) fn defaults_may_enable_hdr(defaults: &crate::raw_defaults::DevelopDefaults) -> bool {
    use crate::raw_defaults::DefaultChoice;
    let s = defaults.settings();
    matches!(s.master, DefaultChoice::Preset { .. })
        || (s.camera_overrides
            && s.cameras
                .iter()
                .any(|c| matches!(c.choice, DefaultChoice::Preset { .. })))
        || s.styles
            .iter()
            .any(|st| matches!(st.choice, DefaultChoice::Preset { .. }))
}
/// What a Library preview shows of AI Denoise (docs/rendering-quality.md#ai-denoise).
/// A preview made with a partial result is never kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewAi {
    /// The edit has no AI Denoise.
    Off,
    /// The edit has AI Denoise, rendered without a result: none was finished.
    Plain,
    /// The edit rendered with a finished result of the installed model.
    Finished,
}
