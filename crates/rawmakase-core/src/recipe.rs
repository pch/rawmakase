//! A photo's edit, as a value of the library's own: the develop settings,
//! changed through the library's rules so that what depends on a setting
//! follows it.
use crate::{Error, Result};
use rawmakase_model::color::curve::ToneCurve;
use rawmakase_model::model::recipe::Recipe as Settings;

/// A photo's edit: every develop setting, as Lightroom and Camera Raw mean
/// them. Made for a photo by [`Photo::starting_recipe`](crate::Photo::starting_recipe),
/// [`Photo::apply_preset`](crate::Photo::apply_preset) and
/// [`Context::recipe_from_preset`](crate::Context::recipe_from_preset), and rendered and
/// exported with that photo.
///
/// Its settings are changed through the library's rules, which keep what
/// depends on them consistent: a slider with [`Photo::set`](crate::Photo::set),
/// so that the white balance the renderer multiplies by follows Temp and
/// Tint, the profile with [`Photo::set_profile`](crate::Photo::set_profile),
/// the point curve through [`Recipe::curve_mut`]'s methods, and HDR and AI
/// Denoise with their switches ([`Recipe::set_hdr`], [`Recipe::set_ai_denoise`]). The rest
/// of the edit (masks, crop, retouching) joins as the library gives it
/// rules of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe(pub(crate) Settings);

impl Recipe {
    /// The point curve, applied after the tone sliders.
    pub fn curve(&self) -> &ToneCurve {
        &self.0.curve
    }

    /// The point curve, to change: [`ToneCurve::insert`], `move_point` and
    /// `remove` keep its points in order and within its limits. Its fields
    /// can be set too, and [`Recipe::validate`] then refuses points out of
    /// order. When the change is done (the [`CurveMut`] dropped), a
    /// switched-off Tone Curve panel is turned back on, as Lightroom does,
    /// so the change shows.
    pub fn curve_mut(&mut self) -> CurveMut<'_> {
        CurveMut {
            before: self.0.clone(),
            recipe: &mut self.0,
        }
    }

    /// The name of the camera profile the recipe renders with, one of
    /// [`Photo::profiles`](crate::Photo::profiles) when the recipe was made
    /// for that photo: `Embedded` for a rendered file's own colors, and
    /// `None` for a RAW developed with its camera's matrix alone. Chosen with
    /// [`Photo::set_profile`](crate::Photo::set_profile).
    pub fn profile(&self) -> Option<&str> {
        self.0.profile.as_deref().map(|p| p.name.as_str())
    }

    /// The film the edit converts a negative of, when it converts one (the
    /// Negative panel's Film choice).
    pub fn negative(&self) -> Option<crate::Film> {
        self.0.negative.as_ref().map(|n| crate::Film::of(n.film))
    }

    /// Whether the edit is in HDR, as the desktop's HDR switch in the Basic
    /// panel turns it on. An HDR export needs it.
    pub fn hdr(&self) -> bool {
        self.0.hdr.is_active()
    }

    /// Turns HDR on or off. The HDR settings are kept while it is off, as
    /// the desktop keeps them.
    pub fn set_hdr(&mut self, on: bool) {
        self.0.hdr.enabled = on;
    }

    /// Whether the recipe renders: each setting within its range, the curve's
    /// points in order, the masks complete. The renderer and an export check
    /// it first; [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) says what
    /// is wrong.
    pub fn validate(&self) -> Result<()> {
        self.0.validate().map_err(invalid)
    }

    /// The whole recipe as RAWmakase saves one: its spots, masks and camera
    /// profile with it, in the versioned form legacy sidecars and native
    /// presets are written in, which [`Recipe::from_json`] and later
    /// releases read. A mask made from a selection names its pixels, which
    /// are kept apart from the recipe. It writes the recipe as it is: one
    /// that does not [validate](Recipe::validate), as a curve changed through
    /// [`Recipe::curve_mut`] past its rules can be, is refused by
    /// `from_json`, so an app that keeps the text over its last save checks
    /// it first, as [`Recipe::save_to`] does.
    pub fn to_json(&self) -> String {
        rawmakase_model::model::saved_format::to_text(&self.0)
    }

    /// A recipe saved by [`Recipe::to_json`], by this release or an earlier
    /// one, brought up to date as a saved edit is. Point Color swatches past
    /// the eighth are left out as it is read, and so are those among the first
    /// eight that Camera Raw would drop, by XMP's validity rule: the swatches
    /// earlier releases rendered.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for text that isn't
    /// a saved recipe, or one of a later release than this.
    pub fn from_json(text: &str) -> Result<Recipe> {
        let recipe = rawmakase_model::model::saved_format::from_text(text)
            .map(Recipe)
            .map_err(invalid)?;
        recipe.validate()?;
        Ok(recipe)
    }

    /// Saves the whole recipe at `path`, as [`Recipe::to_json`] writes it:
    /// written beside it first, synced, then put in place, so a write that
    /// fails or is cut short leaves the file there as it was. Replaces a file
    /// already at `path`.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a recipe that
    /// does not validate, which [`Recipe::load_from`] would refuse: nothing
    /// is written.
    pub fn save_to(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        use std::io::Write;
        self.validate()?;
        rawmakase_model::storage::write_atomic(
            path.as_ref(),
            rawmakase_model::storage::Replace::Overwrite,
            |file| Ok(file.write_all(self.to_json().as_bytes())?),
        )
        .map_err(|e| {
            crate::Error::of(e.context(format!(
                "The edit could not be saved at {}",
                path.as_ref().display()
            )))
        })
    }

    /// The recipe [`Recipe::save_to`] saved at `path`, by this release or an
    /// earlier one, as [`Recipe::from_json`] reads it.
    ///
    /// [`ErrorKind::Missing`](crate::ErrorKind::Missing) when there is no
    /// file; [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for one that
    /// isn't a saved recipe.
    pub fn load_from(path: impl AsRef<std::path::Path>) -> Result<Recipe> {
        let path = path.as_ref();
        let read = |e: std::io::Error| {
            anyhow::Error::from(e).context(format!("The edit at {} can't be read", path.display()))
        };
        let bytes = std::fs::read(path).map_err(|e| crate::Error::of(read(e)))?;
        let text = String::from_utf8(bytes).map_err(|e| {
            invalid(
                anyhow::Error::from(e).context(format!("{} is not a saved recipe", path.display())),
            )
        })?;
        let not_a_recipe = |e: anyhow::Error| {
            invalid(e.context(format!("{} is not a saved recipe", path.display())))
        };
        let recipe =
            rawmakase_model::model::saved_format::from_text(&text).map_err(not_a_recipe)?;
        recipe.validate().map_err(not_a_recipe)?;
        Ok(Recipe(recipe))
    }

    /// Whether AI Denoise's switch is on, as the desktop's switch in the
    /// Detail panel shows it. It renders only with an Amount above 0
    /// ([`Recipe::uses_ai_denoise`]).
    pub fn ai_denoise(&self) -> bool {
        self.0.ai_denoise.enabled
    }

    /// Switches AI Denoise on or off, as Lightroom's Denoise switch does:
    /// switched on, Luminance and Color noise reduction go to 0, since the
    /// denoised photo has no noise left for them; switched off, Color's
    /// defaults come back if it is still at that 0. Its Amount
    /// ([`Parameter::AiDenoiseAmount`](crate::Parameter::AiDenoiseAmount),
    /// 0.5 by default, which the slider shows as 50) is kept either way. A switched-off Detail panel is
    /// turned back on, as a slider in it turns it on. This is the way to
    /// switch it on: a saved recipe with only its switch set keeps Color
    /// noise reduction and renders a little differently.
    pub fn set_ai_denoise(&mut self, on: bool) {
        let before = self.0.clone();
        self.0.switch_ai_denoise(on);
        rawmakase_model::model::edit::turn_on_edited_panel(&before, &mut self.0);
    }

    /// Whether the edit renders AI Denoise, which an export runs with the
    /// `ai-denoise` feature and a renderer doesn't run: switched on
    /// ([`Recipe::set_ai_denoise`]) with an Amount above 0.
    pub fn uses_ai_denoise(&self) -> bool {
        self.0.as_rendered().ai_denoise.renders()
    }

    /// Whether AI Upscale's switch is on, as the desktop's switch in the Detail
    /// panel shows it.
    pub fn ai_upscale(&self) -> bool {
        self.0.ai_upscale.enabled
    }

    /// Switches 2× AI Upscale on or off. Mutually exclusive with AI Denoise
    /// (switching AI Upscale on turns AI Denoise off and restores default Color NR
    /// if needed; manual Sharpening and Noise Reduction are otherwise untouched).
    /// Turns a switched-off Detail panel back on.
    pub fn set_ai_upscale(&mut self, on: bool) {
        let before = self.0.clone();
        self.0.switch_ai_upscale(on);
        rawmakase_model::model::edit::turn_on_edited_panel(&before, &mut self.0);
        if on {
            self.0.panels.set(
                rawmakase_model::model::panels::Panel::Detail,
                rawmakase_model::model::panels::PanelState::On,
            );
        }
    }

    /// Whether the edit renders AI Upscale, which an export runs with the
    /// `ai-upscale` feature and an interactive renderer doesn't run.
    pub fn uses_ai_upscale(&self) -> bool {
        self.0.as_rendered().ai_upscale.renders()
    }
}

/// A recipe's point curve while it is changed, from [`Recipe::curve_mut`]:
/// a [`ToneCurve`] to the code that changes it. Dropped, it turns a
/// switched-off Tone Curve panel back on when the curve changed.
pub struct CurveMut<'a> {
    before: Settings,
    recipe: &'a mut Settings,
}

impl std::ops::Deref for CurveMut<'_> {
    type Target = ToneCurve;
    fn deref(&self) -> &ToneCurve {
        &self.recipe.curve
    }
}

impl std::ops::DerefMut for CurveMut<'_> {
    fn deref_mut(&mut self) -> &mut ToneCurve {
        &mut self.recipe.curve
    }
}

impl Drop for CurveMut<'_> {
    fn drop(&mut self) {
        rawmakase_model::model::edit::turn_on_edited_panel(&self.before, self.recipe);
    }
}

pub(crate) fn invalid(e: anyhow::Error) -> Error {
    Error::of(rawmakase_model::error::Invalid::from_error(e).into())
}

#[cfg(test)]
mod tests {
    use super::Recipe;
    use rawmakase_model::model::panels::{Panel, PanelState};

    #[test]
    fn set_ai_upscale_re_enables_detail_even_when_switch_was_already_on() {
        let mut inner = rawmakase_model::model::recipe::Recipe::default();
        inner.ai_upscale.enabled = true;
        inner.panels.set(Panel::Detail, PanelState::Off);
        let text = rawmakase_model::model::saved_format::to_text(&inner);
        let mut recipe = Recipe::from_json(&text).unwrap();
        assert!(recipe.ai_upscale());
        assert!(!recipe.uses_ai_upscale());

        recipe.set_ai_upscale(true);
        assert!(recipe.uses_ai_upscale());

        // Calling set_ai_upscale(false) when already false must not turn a bypassed
        // Detail panel back on.
        let mut off_inner = rawmakase_model::model::recipe::Recipe::default();
        off_inner.panels.set(Panel::Detail, PanelState::Off);
        let off_text = rawmakase_model::model::saved_format::to_text(&off_inner);
        let mut off_recipe = Recipe::from_json(&off_text).unwrap();
        off_recipe.set_ai_upscale(false);
        assert_eq!(off_recipe.0.panels.state(Panel::Detail), PanelState::Off);
    }
}
