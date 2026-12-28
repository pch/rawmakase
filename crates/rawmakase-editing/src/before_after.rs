//! Before and After's settings rules: what Copy Before Settings to After, Copy
//! After Settings to Before and Swap do to each side, and how Before is framed
//! beside the edit. Applied with [`EditSession::replace_as_step`](crate::EditSession::replace_as_step).
use crate::history::Step;
use rawmakase_model::model::panels::{Panel, PanelState};
use rawmakase_model::model::recipe::Recipe;

/// What a Before/After command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    /// Before's settings become the edit's, as one History step.
    BeforeToAfter,
    /// The edit's settings become Before's.
    AfterToBefore,
    /// Each takes the other's settings; the edit's change is one History step.
    Swap,
}

/// What a [`Transfer`] makes of each side.
#[derive(Debug, PartialEq)]
pub struct Transferred {
    /// Before's new settings, if they change.
    pub before: Option<Recipe>,
    /// The edit's new settings and the History step that names the change, if
    /// they change.
    pub after: Option<(Recipe, Step)>,
}

/// `transfer` between Before's settings, `before` (unframed, as copied to it
/// or the photo's starting settings), and the edit's, `after`. What the edit
/// takes from Before is framed as the edit is, so the crop and orientation
/// stay; Before takes the edit's settings whole. Settings already the edit's
/// are no change of it.
pub fn transfer(transfer: Transfer, before: Recipe, after: &Recipe) -> Transferred {
    let to_after = |step: &str| {
        let framed = framed_like(before.clone(), after);
        (framed != *after).then(|| (framed, Step::new(step, "")))
    };
    match transfer {
        Transfer::AfterToBefore => Transferred {
            before: Some(after.clone()),
            after: None,
        },
        Transfer::BeforeToAfter => Transferred {
            before: None,
            after: to_after("Copy Before Settings to After"),
        },
        Transfer::Swap => Transferred {
            before: Some(after.clone()),
            after: to_after("Swap Before and After Settings"),
        },
    }
}

/// `before` with the edit's crop and orientation, so both sides show the same
/// part of the photo, as the full-frame Before always has.
pub fn framed_like(mut before: Recipe, edit: &Recipe) -> Recipe {
    before.crop = edit.crop;
    before.rotation = edit.rotation;
    before.flip_x = edit.flip_x;
    before.flip_y = edit.flip_y;
    before.straighten = edit.straighten;
    // Whether that angle is Auto's goes with it.
    before.straighten_auto = edit.straighten_auto;
    before
}

/// `before` with `edit`'s rendered lens profile corrections applied for display.
///
/// When `edit`'s Lens Corrections panel is on, Before takes `edit`'s profile
/// choice, amounts, chromatic aberration and built-in/file switches while
/// keeping its own manual lens controls (and clearing any manual controls that
/// Before had hidden behind a switched-off Lens Corrections panel so turning
/// the panel on for the profile does not expose them). When `edit`'s panel is
/// off, Before resets profile corrections to their defaults and keeps
/// `edit.lens_builtin && default_lens_builtin` (matching
/// [`Recipe::resolved_hdr`]: a camera's default-on built-in correction stays on
/// only when `edit` had it on, while optional built-in data turns off).
///
/// Separate from [`framed_like`] so [`transfer`] (`Copy Before to After`,
/// `Swap`) still transfers Before's actual lens settings.
pub fn match_lens_profile(mut before: Recipe, edit: &Recipe, default_lens_builtin: bool) -> Recipe {
    let edit_on = edit.panels.state(Panel::LensCorrections) == PanelState::On;
    if edit_on {
        if before.panels.state(Panel::LensCorrections) == PanelState::Off {
            let defaults = Recipe::default();
            before.lens_manual_distortion = defaults.lens_manual_distortion;
            before.effects.defringe = defaults.effects.defringe;
            before.effects.defringe_ranges = defaults.effects.defringe_ranges;
            before.effects.lens_vignette = defaults.effects.lens_vignette;
            before.effects.lens_vignette_midpoint = defaults.effects.lens_vignette_midpoint;
            before.panels.set(Panel::LensCorrections, PanelState::On);
        }
        before.lens_builtin = edit.lens_builtin;
        before.lens_file_correction = edit.lens_file_correction;
        before.lens_profile = edit.lens_profile;
        before.lens_profile_choice = edit.lens_profile_choice.clone();
        before.lens_distortion = edit.lens_distortion;
        before.lens_vignetting = edit.lens_vignetting;
        before.lens_ca = edit.lens_ca;
    } else {
        let defaults = Recipe::default();
        before.lens_builtin = edit.lens_builtin && default_lens_builtin;
        before.lens_file_correction = defaults.lens_file_correction;
        before.lens_profile = false;
        before.lens_profile_choice = defaults.lens_profile_choice;
        before.lens_distortion = defaults.lens_distortion;
        before.lens_vignetting = defaults.lens_vignetting;
        before.lens_ca = false;
    }
    before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sides() -> (Recipe, Recipe) {
        let before = Recipe {
            contrast: 0.3,
            ..Recipe::default()
        };
        let after = Recipe {
            exposure: 1.,
            crop: [0.1, 0.1, 0.9, 0.9],
            ..Recipe::default()
        };
        (before, after)
    }

    #[test]
    fn copying_before_to_after_keeps_the_edits_framing() {
        let (before, after) = sides();
        let out = transfer(Transfer::BeforeToAfter, before, &after);
        assert_eq!(out.before, None);
        let (edit, step) = out.after.unwrap();
        assert_eq!((edit.contrast, edit.exposure), (0.3, 0.));
        assert_eq!(edit.crop, after.crop);
        assert_eq!(step.name, "Copy Before Settings to After");
    }

    #[test]
    fn a_swap_gives_before_the_edit_whole_and_the_edit_before_framed() {
        let (before, after) = sides();
        let out = transfer(Transfer::Swap, before, &after);
        assert_eq!(out.before.as_ref(), Some(&after));
        let (edit, step) = out.after.unwrap();
        assert_eq!((edit.contrast, edit.crop), (0.3, after.crop));
        assert_eq!(step.name, "Swap Before and After Settings");
    }

    #[test]
    fn copying_after_to_before_leaves_the_edit() {
        let (before, after) = sides();
        let out = transfer(Transfer::AfterToBefore, before, &after);
        assert_eq!(out.before.as_ref(), Some(&after));
        assert_eq!(out.after, None);
    }

    #[test]
    fn settings_already_the_edits_are_no_change_of_it() {
        let (_, after) = sides();
        let unframed = Recipe {
            crop: [0., 0., 1., 1.],
            ..after.clone()
        };
        assert_eq!(
            transfer(Transfer::BeforeToAfter, unframed, &after).after,
            None
        );
    }

    #[test]
    fn match_lens_profile_copies_after_profile_without_manual_or_tone() {
        let before = Recipe {
            contrast: 0.3,
            lens_manual_distortion: 0.15,
            ..Recipe::default()
        };
        let mut after = Recipe {
            exposure: 1.,
            lens_profile: true,
            lens_distortion: 1.4,
            lens_vignetting: 0.7,
            lens_ca: true,
            lens_file_correction: false,
            lens_manual_distortion: -0.4,
            ..Recipe::default()
        };
        after.lens_profile_choice.setup = rawmakase_model::lens::choice::LensProfileSetup::Custom;
        let out = match_lens_profile(before, &after, true);
        assert!(out.lens_profile);
        assert_eq!(out.lens_profile_choice, after.lens_profile_choice);
        assert_eq!(out.lens_distortion, 1.4);
        assert_eq!(out.lens_vignetting, 0.7);
        assert!(out.lens_ca);
        assert!(!out.lens_file_correction);
        // Tone and manual lens distortion remain Before's own.
        assert_eq!(out.contrast, 0.3);
        assert_eq!(out.exposure, 0.);
        assert_eq!(out.lens_manual_distortion, 0.15);
    }

    #[test]
    fn match_lens_profile_respects_switched_off_lens_panel_in_after() {
        let before = Recipe {
            lens_profile: true,
            lens_distortion: 1.5,
            lens_vignetting: 0.5,
            lens_ca: true,
            lens_builtin: true,
            lens_file_correction: false,
            ..Recipe::default()
        };
        let mut after = Recipe {
            lens_profile: true,
            lens_distortion: 1.8,
            lens_ca: true,
            lens_builtin: true,
            lens_file_correction: false,
            ..Recipe::default()
        };
        after.panels.set(Panel::LensCorrections, PanelState::Off);
        // Optional built-in lens (`default_lens_builtin == false`) turns off too.
        let out = match_lens_profile(before, &after, false);
        assert!(!out.lens_profile);
        assert_eq!(out.lens_distortion, 1.);
        assert_eq!(out.lens_vignetting, 1.);
        assert!(!out.lens_ca);
        assert!(out.lens_file_correction);
        assert!(!out.lens_builtin);

        // A legacy edit with `lens_builtin == false` stays off even on a
        // camera whose built-in correction is `default_on`.
        let legacy_before = Recipe {
            lens_builtin: true,
            ..Recipe::default()
        };
        let mut legacy_after = Recipe {
            lens_builtin: false,
            ..Recipe::default()
        };
        legacy_after
            .panels
            .set(Panel::LensCorrections, PanelState::Off);
        let legacy_out = match_lens_profile(legacy_before, &legacy_after, true);
        assert!(!legacy_out.lens_builtin);
    }

    #[test]
    fn match_lens_profile_does_not_expose_before_manual_edits_behind_off_panel() {
        let mut before = Recipe {
            lens_manual_distortion: 0.4,
            ..Recipe::default()
        };
        before.effects.defringe = [4., 2.];
        before.effects.lens_vignette = -0.3;
        before.panels.set(Panel::LensCorrections, PanelState::Off);
        let after = Recipe {
            lens_profile: true,
            lens_distortion: 1.2,
            ..Recipe::default()
        };
        let out = match_lens_profile(before, &after, true);
        assert_eq!(out.panels.state(Panel::LensCorrections), PanelState::On);
        assert!(out.lens_profile);
        assert_eq!(out.lens_distortion, 1.2);
        assert_eq!(out.lens_manual_distortion, 0.);
        assert_eq!(out.effects.defringe, [0.; 2]);
        assert_eq!(out.effects.lens_vignette, 0.);
    }
}
