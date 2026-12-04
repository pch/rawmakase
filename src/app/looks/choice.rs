//! Pure profile-selection helper shared by the Looks tab and thumbnail
//! renderers.
use crate::camera_data::Metadata;
use crate::camera_profiles::CameraProfile;
use crate::model::recipe::Recipe;
use std::sync::Arc;

/// Whether two profile choices are one. The pointers first: comparing a LUT's
/// table would read megabytes each frame.
pub(in crate::app) fn same(a: Option<&Arc<CameraProfile>>, b: Option<&Arc<CameraProfile>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// `recipe` with `profile` chosen as the Profile menu chooses it, the Treatment
/// following: what a tile renders and a hover previews.
pub(in crate::app) fn chosen(
    recipe: &Recipe,
    profile: Option<&Arc<CameraProfile>>,
    m: &Metadata,
) -> Recipe {
    // The photo's own look is the edit as it is, its Amount included, as a
    // click on it changes nothing.
    if same(recipe.profile.as_ref(), profile) {
        return recipe.clone();
    }
    let mut r = recipe.clone();
    let old = r.choose_profile(profile.cloned(), Some(m));
    // A click's first black & white conversion also mixes the gray from the
    // photo's colors; a tile or a preview skips that measure, so its gray may
    // differ a little from the photo's once clicked.
    crate::develop::black_white::TreatmentChoice::follow_profile_treatment(
        &mut r,
        old.as_deref(),
        None,
    );
    r
}
