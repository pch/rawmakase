//! Before and After's settings rules: what Copy Before Settings to After, Copy
//! After Settings to Before and Swap do to each side, and how Before is framed
//! beside the edit. Applied with [`EditSession::replace_as_step`](crate::EditSession::replace_as_step).
use crate::history::Step;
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
}
