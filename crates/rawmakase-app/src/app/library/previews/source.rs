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
    /// Lightroom develop settings from an imported catalog.
    Lightroom(String, Option<Orientation>),
    /// No edit: the raw defaults, as Develop would open the photo.
    Defaults(PreviewDefaults),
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
    pub orientation: Option<Orientation>,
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
}

impl EditSource {
    pub fn defaults(defaults: &PreviewDefaults, orientation: Option<Orientation>) -> Self {
        Self::Defaults(PreviewDefaults {
            orientation,
            ..defaults.clone()
        })
    }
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
        })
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
            PreviewEdit::Lightroom(text, target) => Some(Self::Lightroom(text, target)),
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
            Some(Self::Lightroom(text, target)) => Start::Lightroom(text.clone(), *target),
            Some(Self::Defaults(defaults)) => {
                Start::Defaults(defaults.develop.clone(), defaults.orientation)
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
    /// The tag before catalog orientation was taken into account, and the
    /// orientation the file must have for those pixels to still be correct.
    pub(super) fn earlier_preview(&self) -> Option<(String, Orientation)> {
        let (earlier, target) = match self {
            Self::Lightroom(text, Some(target)) => (Self::Lightroom(text.clone(), None), *target),
            Self::Defaults(d) => (Self::defaults(d, None), d.orientation?),
            _ => return None,
        };
        Some((earlier.preview_tag(PreviewAi::Off), target))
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
            }
            Self::Unreadable(why) => ("unreadable", why).hash(&mut h),
            Self::Lightroom(text, orientation) => {
                ("lightroom", text).hash(&mut h);
                if let Some(target) = orientation {
                    target.hash(&mut h);
                }
            }
            Self::Defaults(PreviewDefaults {
                develop,
                profiles,
                orientation,
            }) => {
                ("defaults", format!("{develop:?}"), profiles).hash(&mut h);
                if let Some(target) = orientation {
                    target.hash(&mut h);
                }
            }
        }
        crate::raw::developed().hash(&mut h);
        format!("edit-{:016x}", h.finish())
    }
    /// Identifies this edit's Library preview in the preview cache: [`Self::tag`],
    /// how the preview is rendered (Develop's Fit path), so previews rendered
    /// another way are made again rather than shown beside new ones, and, for an
    /// edit with AI Denoise, whether it shows the installed model's result.
    pub fn preview_tag(&self, ai: PreviewAi) -> String {
        self.preview_tag_of(ai, &crate::ai_denoise::model_tag())
    }
    /// [`preview_tag`](Self::preview_tag) with AI Denoise's result from `model`.
    pub fn preview_tag_of(&self, ai: PreviewAi, model: &str) -> String {
        let tag = self.tag();
        match ai {
            PreviewAi::Off => format!("{tag}-fit"),
            // Not "-fit": before AI Denoise was told apart, Develop kept its renders
            // with the result under the edit's plain tag. They are not shown again.
            PreviewAi::Plain => format!("{tag}-fit-noai"),
            PreviewAi::Finished => format!("{tag}-fit-ai-{model}"),
        }
    }
    /// The profile library this source's identity names, which a render must be
    /// resolved against to be kept under [`Self::tag`]: the defaults', as the
    /// app last read it. A saved or Lightroom edit names its profile itself.
    pub fn profile_library(&self) -> Option<&str> {
        match self {
            Self::Defaults(defaults) => Some(&defaults.profiles),
            Self::Recipe(_) | Self::Unreadable(_) | Self::Lightroom(..) => None,
        }
    }
    /// Whether this edit renders AI Denoise, as far as the Library tells without
    /// opening the file: a RAWmakase edit with it on. A Lightroom edit or the
    /// defaults render without it here, as they did before.
    pub fn renders_ai(&self) -> bool {
        matches!(self, Self::Recipe(saved) if saved.recipe.as_rendered().ai_denoise.renders())
    }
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
