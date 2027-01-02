use super::super::{GroupInclusion, GroupSelection, SettingGroup, Source, Target, transfer};
use super::*;
use crate::camera_data::Metadata;
use crate::model::masks::{
    BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_OBJECT, LocalAdjust, MaskId,
};
use crate::model::recipe::Recipe;

fn radial(x: f32) -> MaskShape {
    MaskShape::Radial {
        center: [x, 0.5],
        radii: [0.4; 2],
        angle: 0.,
        feather: 0.5,
    }
}
fn brush() -> MaskShape {
    MaskShape::Brush {
        strokes: Vec::new(),
    }
}
fn raster(id: char, feature: Option<&str>) -> MaskShape {
    MaskShape::Bitmap(BitmapMask {
        id: format!("sha256:{}", id.to_string().repeat(64)),
        width: 4,
        height: 4,
        sampling: BITMAP_SAMPLING,
        source: feature.map(|f| BitmapSource {
            feature: f.into(),
            model: String::new(),
            input: String::new(),
        }),
    })
}
fn mask(name: &str, shapes: Vec<MaskShape>, exposure: f32) -> MaskGroup {
    MaskGroup {
        name: name.into(),
        components: shapes.into_iter().map(MaskComponent::new).collect(),
        adjust: LocalAdjust {
            exposure,
            ..Default::default()
        },
        ..Default::default()
    }
}
fn photo(width: u32, height: u32) -> Metadata {
    Metadata {
        width,
        height,
        ..Default::default()
    }
}
fn masking() -> GroupSelection {
    let mut s = GroupSelection::none();
    s.set(SettingGroup::Masking, GroupInclusion::Included);
    s
}
/// `from`'s masks synced over `to`'s, both photos 3:2 unless given.
fn sync(from: &[MaskGroup], to: &[MaskGroup], selection: &GroupSelection) -> Transferred {
    sync_between(from, to, selection, &photo(6000, 4000), &photo(6000, 4000))
}
fn sync_between(
    from: &[MaskGroup],
    to: &[MaskGroup],
    selection: &GroupSelection,
    source: &Metadata,
    target: &Metadata,
) -> Transferred {
    let source_recipe = Recipe {
        masks: from.to_vec(),
        ..Default::default()
    };
    let to = Recipe {
        masks: to.to_vec(),
        ..Default::default()
    };
    transfer(
        Source {
            recipe: &source_recipe,
            metadata: source,
        },
        &to,
        selection,
        Target {
            metadata: target,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    )
}
use super::super::Transferred;
fn outcomes(t: &Transferred) -> Vec<(&str, MaskOutcome)> {
    t.masks
        .iter()
        .map(|r| (r.name.as_str(), r.outcome))
        .collect()
}
fn names(masks: &[MaskGroup]) -> Vec<String> {
    crate::model::masks::display_names(masks)
}

/// Syncing a vignette made lighter updates every photo's copy of it in its
/// place, adds it where there's none, and leaves the target's other masks.
#[test]
fn a_mask_replaces_the_one_of_its_name_and_is_added_where_there_is_none() {
    let vignette = mask("Vignette", vec![radial(0.5)], -0.5);
    let sky = mask("Sky", vec![radial(0.2)], 0.3);
    let target = [
        mask("Face", vec![brush()], 0.2),
        mask("Vignette", vec![radial(0.4)], -1.),
    ];
    let out = sync(&[vignette.clone(), sky.clone()], &target, &masking());
    assert_eq!(names(&out.recipe.masks), ["Face", "Vignette", "Sky"]);
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(
        out.recipe.masks[1], vignette,
        "replaced whole, shape and all"
    );
    assert_eq!(out.recipe.masks[2], sky);
    assert_eq!(
        outcomes(&out),
        [
            ("Vignette", MaskOutcome::Replaced),
            ("Sky", MaskOutcome::Added)
        ]
    );
}

/// A look on an Entire Image mask syncs to a photo of another shape, over the
/// look it had there, and leaves the photo's other masks and global sliders.
#[test]
fn an_entire_image_mask_goes_to_a_photo_of_any_shape() {
    let look = mask("Look", vec![MaskShape::EntireImage], 0.5);
    assert!(travels(&look));
    let face = mask("Face", vec![brush()], 0.2);
    let target = [
        mask("Look", vec![MaskShape::EntireImage], -1.),
        face.clone(),
    ];
    let out = sync_between(
        std::slice::from_ref(&look),
        &target,
        &masking(),
        &photo(6000, 4000),
        &photo(4000, 5000),
    );
    assert_eq!(out.recipe.masks, [look, face]);
    assert_eq!(outcomes(&out), [("Look", MaskOutcome::Replaced)]);
}

/// Of repeated names on the target, the first is the match; the rest stay.
#[test]
fn of_repeated_names_the_first_is_the_match() {
    let source = mask("A", vec![radial(0.5)], 1.);
    let target = [
        mask("A", vec![radial(0.1)], 0.),
        mask("A", vec![radial(0.9)], 0.),
    ];
    let out = sync(std::slice::from_ref(&source), &target, &masking());
    assert_eq!(out.recipe.masks, [source, target[1].clone()]);
}

/// A mask saved unnamed by an earlier release matches by the name it shows,
/// worked out from its kind, and its copy saves that name.
#[test]
fn an_unnamed_mask_matches_by_its_kind_and_its_copy_saves_the_name() {
    let source = mask("", vec![radial(0.5)], 1.);
    let target = [mask("", vec![brush()], 0.), mask("", vec![radial(0.1)], 0.)];
    let out = sync(&[source], &target, &masking());
    assert_eq!(out.recipe.masks.len(), 2);
    assert_eq!(out.recipe.masks[1].name, "Radial Gradient");
    assert_eq!(out.recipe.masks[1].adjust.exposure, 1.);
    assert_eq!(out.recipe.masks[0], target[0]);
}

/// Masks left out of the scope by name stay where they are on both photos.
#[test]
fn a_mask_left_out_goes_nowhere() {
    let mut selection = masking();
    selection.masks_mut().set("Sky", false);
    let target = [mask("Sky", vec![radial(0.1)], 0.)];
    let out = sync(
        &[
            mask("Sky", vec![radial(0.2)], 1.),
            mask("Vignette", vec![radial(0.5)], -1.),
        ],
        &target,
        &selection,
    );
    assert_eq!(names(&out.recipe.masks), ["Sky", "Vignette"]);
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(outcomes(&out), [("Vignette", MaskOutcome::Added)]);
}

/// A brush means the same only on a frame of its photo's shape: to a 4:3
/// photo, or one turned to portrait, its mask is left off and the target's
/// match kept. Gradients go to any frame.
#[test]
fn a_brush_goes_only_to_a_frame_of_the_same_shape() {
    let painted = mask("Face", vec![brush(), radial(0.5)], 0.4);
    let vignette = mask("Vignette", vec![radial(0.5)], -1.);
    let target = [mask("Face", vec![radial(0.3)], 0.)];
    let three_two = photo(6000, 4000);
    for other in [photo(4000, 3000), photo(4000, 6000)] {
        let out = sync_between(
            &[painted.clone(), vignette.clone()],
            &target,
            &masking(),
            &three_two,
            &other,
        );
        assert_eq!(out.recipe.masks, [target[0].clone(), vignette.clone()]);
        assert_eq!(
            outcomes(&out),
            [
                ("Face", MaskOutcome::LeftOff(LeftOff::FrameShape)),
                ("Vignette", MaskOutcome::Added)
            ]
        );
    }
    // The camera's crop to the same shape is the same frame.
    let out = sync_between(
        std::slice::from_ref(&painted),
        &[],
        &masking(),
        &three_two,
        &photo(3000, 2001),
    );
    assert_eq!(out.recipe.masks, [painted]);
}

/// Subject and Sky reuse the target's own raster from the mask they replace,
/// keeping the source's operation and inversion: a Background with a brush
/// subtracted, synced over a target's Background, keeps the target's
/// selection and gains the brush. Without one to reuse, it's left off.
#[test]
fn a_models_part_reuses_the_targets_own_selection() {
    let mut background = mask("Background", vec![raster('a', None), brush()], 0.5);
    background.components[0].invert = true;
    background.components[1].op = crate::model::masks::MaskOp::Subtract;
    let mut own = mask("Background", vec![raster('b', Some(FEATURE_SUBJECT))], 0.);
    own.components[0].invert = true;
    let out = sync(&[background.clone()], &[own.clone()], &masking());
    let got = &out.recipe.masks[0];
    assert_eq!(got.components[0].shape, own.components[0].shape);
    assert!(got.components[0].invert);
    assert_eq!(got.components[1], background.components[1]);
    assert_eq!(got.adjust.exposure, 0.5);
    assert_eq!(outcomes(&out), [("Background", MaskOutcome::Replaced)]);

    // A target without a Subject of its own in its match, or without a match.
    let sky = mask("Sky", vec![raster('c', Some(FEATURE_SKY))], 0.2);
    for target in [vec![], vec![mask("Sky", vec![radial(0.5)], 0.)]] {
        let out = sync(&[sky.clone(), background.clone()], &target, &masking());
        assert_eq!(out.recipe.masks, target);
        assert_eq!(
            outcomes(&out),
            [
                ("Sky", MaskOutcome::LeftOff(LeftOff::NeedsModel("Sky"))),
                (
                    "Background",
                    MaskOutcome::LeftOff(LeftOff::NeedsModel("Subject"))
                )
            ]
        );
    }
}

/// A mask with a part picked with clicks (Object) stays whole on its photo,
/// and the target's mask of its name is left as it is.
#[test]
fn a_mask_picked_with_clicks_stays_on_its_photo() {
    let object = mask(
        "Dog",
        vec![raster('d', Some(FEATURE_OBJECT)), radial(0.5)],
        1.,
    );
    assert!(!travels(&object));
    assert!(travels(&mask(
        "Sky",
        vec![raster('c', Some(FEATURE_SKY))],
        0.
    )));
    let target = [mask("Dog", vec![radial(0.1)], 0.)];
    let out = sync(&[object], &target, &masking());
    assert_eq!(out.recipe.masks, target);
    assert_eq!(
        outcomes(&out),
        [("Dog", MaskOutcome::LeftOff(LeftOff::StaysOnPhoto))]
    );
}

/// A photo full of masks takes no new one, but its matches are still
/// replaced.
#[test]
fn a_full_photo_takes_no_new_mask() {
    let target: Vec<_> = (0..MAX_GROUPS)
        .map(|i| mask(&format!("M{i}"), vec![radial(0.5)], 0.))
        .collect();
    let out = sync(
        &[
            mask("New", vec![radial(0.5)], 1.),
            mask("M3", vec![radial(0.2)], 1.),
        ],
        &target,
        &masking(),
    );
    assert_eq!(out.recipe.masks.len(), MAX_GROUPS);
    assert_eq!(out.recipe.masks[3].adjust.exposure, 1.);
    assert_eq!(
        outcomes(&out),
        [
            ("New", MaskOutcome::LeftOff(LeftOff::NoRoom)),
            ("M3", MaskOutcome::Replaced)
        ]
    );
}

fn id(n: u64) -> Option<MaskId> {
    Some(MaskId::new(1, std::num::NonZeroU64::new(n).unwrap()))
}

/// Auto Sync takes from a step only the masks it changed: a slider sends the
/// mask's settings, and each target keeps its own shape, moved by hand or
/// not; moving the shape sends it whole.
#[test]
fn auto_sync_sends_a_masks_settings_or_the_whole_mask_as_the_step_changed_it() {
    let mut vignette = mask("Vignette", vec![radial(0.5)], -0.5);
    vignette.id = id(1);
    let mut face = mask("Face", vec![radial(0.3)], 0.2);
    face.id = id(2);
    let before = Recipe {
        masks: vec![vignette, face],
        ..Default::default()
    };
    let target = [mask("Vignette", vec![radial(0.45)], -0.5)];

    let mut lighter = before.clone();
    lighter.masks[0].adjust.exposure = -0.2;
    let step = masking().changed(&before, &lighter);
    assert!(step.contains(SettingGroup::Masking));
    let out = sync(&lighter.masks, &target, &step);
    assert_eq!(outcomes(&out), [("Vignette", MaskOutcome::Replaced)]);
    assert_eq!(out.recipe.masks[0].adjust.exposure, -0.2);
    assert_eq!(out.recipe.masks[0].components, target[0].components);

    let mut moved = before.clone();
    moved.masks[0].components[0].shape = radial(0.6);
    let step = masking().changed(&before, &moved);
    let out = sync(&moved.masks, &target, &step);
    assert_eq!(out.recipe.masks[0].components, moved.masks[0].components);

    // A step that changed no mask leaves Masking out.
    let mut exposure = before.clone();
    exposure.exposure = 1.;
    assert!(
        !masking()
            .changed(&before, &exposure)
            .contains(SettingGroup::Masking)
    );
    // Nor does deleting one: the other photos keep theirs.
    let mut deleted = before.clone();
    deleted.masks.remove(0);
    assert!(
        !masking()
            .changed(&before, &deleted)
            .contains(SettingGroup::Masking)
    );
}

/// Renaming a mask with Auto Sync on renames its matches, found by the old
/// name, rather than adding a second mask; and a rename then a slider, joined
/// into one batch, still reaches the mask by its old name.
#[test]
fn auto_sync_renames_the_matches_of_a_renamed_mask() {
    let mut vignette = mask("Radial Gradient", vec![radial(0.5)], -0.5);
    vignette.id = id(1);
    let before = Recipe {
        masks: vec![vignette],
        ..Default::default()
    };
    let mut renamed = before.clone();
    renamed.masks[0].name = "Vignette".into();
    let mut darker = renamed.clone();
    darker.masks[0].adjust.exposure = -1.;
    let mut step = masking().changed(&before, &renamed);
    step.add(&masking().changed(&renamed, &darker));
    let target = [
        mask("Face", vec![brush()], 0.),
        mask("Radial Gradient", vec![radial(0.4)], -0.5),
    ];
    let out = sync(&darker.masks, &target, &step);
    assert_eq!(names(&out.recipe.masks), ["Face", "Vignette"]);
    assert_eq!(out.recipe.masks[1].adjust.exposure, -1.);
    assert_eq!(out.recipe.masks[1].components, target[1].components);
}

/// A step's masks joined with a later step's: whole wins over settings, and
/// a rename's old name is kept through a second rename.
#[test]
fn joined_steps_send_the_most_either_sent() {
    let mut a = mask("A", vec![radial(0.5)], 0.);
    a.id = id(1);
    let r0 = Recipe {
        masks: vec![a],
        ..Default::default()
    };
    let mut r1 = r0.clone();
    r1.masks[0].name = "B".into();
    let mut r2 = r1.clone();
    r2.masks[0].name = "C".into();
    r2.masks[0].components[0].shape = radial(0.1);
    let mut step = masking().changed(&r0, &r1);
    step.add(&masking().changed(&r1, &r2));
    let choice = step.masks();
    assert_eq!(choice.changed.as_ref().map(Vec::len), Some(1));
    assert_eq!(
        choice.change(&r2.masks[0], "C"),
        Some(MaskChange {
            whole: true,
            renamed_from: Some("A".into()),
            added: false,
        })
    );
}

/// The status line's summary over a batch's photos.
#[test]
fn a_tally_says_what_became_of_each_mask() {
    let report = |name: &str, outcome| MaskReport {
        name: name.into(),
        outcome,
    };
    let mut tally = MaskTally::default();
    for _ in 0..3 {
        tally.add(&[report("Vignette", MaskOutcome::Replaced)]);
    }
    for _ in 0..2 {
        tally.add(&[report("Vignette", MaskOutcome::Added)]);
    }
    tally.add(&[
        report("Face", MaskOutcome::LeftOff(LeftOff::FrameShape)),
        report("Dog", MaskOutcome::LeftOff(LeftOff::StaysOnPhoto)),
        report("Old", MaskOutcome::Deleted),
    ]);
    assert!(tally.any_left_off());
    assert_eq!(
        tally.sentences(true),
        [
            "Vignette replaced on 3 photos and added to 2",
            "Face left off 1 photo (different frame shape)",
            "Dog stays on its photo",
            "Old deleted from 1 photo",
        ]
    );
    let mut one = MaskTally::default();
    one.add(&[
        report("Sky", MaskOutcome::Added),
        report("Sky 2", MaskOutcome::LeftOff(LeftOff::NeedsModel("Sky"))),
    ]);
    assert_eq!(
        one.sentences(false),
        ["Sky added", "Sky 2 left off (needs Select Sky there)"]
    );
}

fn deleting(name: &str) -> GroupSelection {
    let mut step = masking();
    *step.masks_mut() = MaskChoice::default().deleting(&[], &[], name);
    step
}

/// A mask the user deleted from every photo goes from each target, the first
/// of its name, and nothing else changes.
#[test]
fn a_mask_deleted_from_every_photo_goes_from_the_targets() {
    let target = [
        mask("Vignette", vec![radial(0.5)], -1.),
        mask("Face", vec![brush()], 0.2),
        mask("Vignette", vec![radial(0.4)], -1.),
    ];
    let out = sync(&[], &target, &deleting("Vignette"));
    assert_eq!(out.recipe.masks, [target[1].clone(), target[2].clone()]);
    assert_eq!(outcomes(&out), [("Vignette", MaskOutcome::Deleted)]);
    // A target without one is left as it is.
    let out = sync(&[], &target[1..2], &deleting("Sky"));
    assert_eq!(out.recipe.masks, target[1..2]);
    assert!(out.masks.is_empty());
}

/// Deleted and then made again under its name, joined into one batch, the
/// old mask goes and the new one is added at the end. A rename then a delete
/// deletes by the old name the targets still have.
#[test]
fn joined_steps_delete_before_they_add() {
    let mut old = mask("Radial Gradient", vec![radial(0.5)], -1.);
    old.id = id(1);
    let r0 = Recipe {
        masks: vec![old, mask("Face", vec![brush()], 0.)],
        ..Default::default()
    };
    let mut r1 = r0.clone();
    r1.masks.remove(0);
    let mut r2 = r1.clone();
    let mut new = mask("Radial Gradient", vec![radial(0.2)], 0.5);
    new.id = id(2);
    r2.masks.push(new);
    let mut step = deleting("Radial Gradient");
    step.add(&masking().changed(&r1, &r2));
    let target = [
        mask("Radial Gradient", vec![radial(0.5)], -1.),
        mask("Face", vec![brush()], 0.),
    ];
    let out = sync(&r2.masks, &target, &step);
    assert_eq!(names(&out.recipe.masks), ["Face", "Radial Gradient"]);
    assert_eq!(out.recipe.masks[1].adjust.exposure, 0.5);

    let mut renamed = r0.clone();
    renamed.masks[0].name = "Vignette".into();
    let mut step = masking().changed(&r0, &renamed);
    step.add(&deleting("Vignette"));
    let out = sync(&r1.masks, &target, &step);
    assert_eq!(names(&out.recipe.masks), ["Face"]);
}

/// A slider on a brushed mask reaches a target of another frame shape: only
/// the settings go, and the target keeps its own strokes. Its rename does
/// too. A mask with a part picked with clicks still stays, as its match is
/// left as it is.
#[test]
fn a_brushed_masks_settings_go_to_any_frame_shape() {
    let mut face = mask("Face", vec![brush()], 0.);
    face.id = id(1);
    let before = Recipe {
        masks: vec![face],
        ..Default::default()
    };
    let target = [mask("Face", vec![brush(), radial(0.4)], 0.)];
    let three_two = photo(6000, 4000);
    let portrait = photo(4000, 6000);

    let mut brighter = before.clone();
    brighter.masks[0].adjust.exposure = 1.;
    let step = masking().changed(&before, &brighter);
    let out = sync_between(&brighter.masks, &target, &step, &three_two, &portrait);
    assert_eq!(outcomes(&out), [("Face", MaskOutcome::Replaced)]);
    assert_eq!(out.recipe.masks[0].adjust.exposure, 1.);
    assert_eq!(out.recipe.masks[0].components, target[0].components);

    let mut renamed = before.clone();
    renamed.masks[0].name = "Cheek".into();
    let step = masking().changed(&before, &renamed);
    let out = sync_between(&renamed.masks, &target, &step, &three_two, &portrait);
    assert_eq!(names(&out.recipe.masks), ["Cheek"]);

    // A new part sends the mask whole, which a frame of another shape
    // can't take.
    let mut painted = before.clone();
    painted.masks[0]
        .components
        .push(MaskComponent::new(radial(0.2)));
    let step = masking().changed(&before, &painted);
    let out = sync_between(&painted.masks, &target, &step, &three_two, &portrait);
    assert_eq!(out.recipe.masks, target);
    assert_eq!(
        outcomes(&out),
        [("Face", MaskOutcome::LeftOff(LeftOff::FrameShape))]
    );

    let mut object = mask("Face", vec![raster('o', Some(FEATURE_OBJECT))], 0.);
    object.id = id(2);
    let before = Recipe {
        masks: vec![object],
        ..Default::default()
    };
    let mut brighter = before.clone();
    brighter.masks[0].adjust.exposure = 1.;
    let step = masking().changed(&before, &brighter);
    let out = sync(&brighter.masks, &target, &step);
    assert_eq!(out.recipe.masks, target);
    assert_eq!(
        outcomes(&out),
        [("Face", MaskOutcome::LeftOff(LeftOff::StaysOnPhoto))]
    );
}

/// Of two source masks of one name, Auto Sync sends only the one the step
/// changed: the other, unchanged, doesn't overwrite it on the target.
#[test]
fn auto_sync_sends_only_the_mask_it_changed_of_a_repeated_name() {
    let mut first = mask("A", vec![radial(0.5)], 0.);
    first.id = id(1);
    let mut second = mask("A", vec![radial(0.2)], 0.);
    second.id = id(2);
    let before = Recipe {
        masks: vec![first, second],
        ..Default::default()
    };
    let target = [mask("A", vec![radial(0.4)], 0.)];
    for changed in 0..2 {
        let mut after = before.clone();
        after.masks[changed].adjust.exposure = 1.;
        let step = masking().changed(&before, &after);
        let out = sync(&after.masks, &target, &step);
        assert_eq!(out.recipe.masks.len(), 1);
        assert_eq!(out.recipe.masks[0].adjust.exposure, 1., "mask {changed}");
        assert_eq!(outcomes(&out), [("A", MaskOutcome::Replaced)]);
    }
}

/// Steps joined into one batch across a change of Sync Scope send each
/// mask as its own step chose: one taken in again by the later step goes.
#[test]
fn joined_steps_send_a_mask_the_later_scope_takes_in() {
    let mut vignette = mask("Vignette", vec![radial(0.5)], 0.);
    vignette.id = id(1);
    let mut glow = mask("Glow", vec![radial(0.2)], 0.);
    glow.id = id(2);
    let r0 = Recipe {
        masks: vec![vignette, glow],
        ..Default::default()
    };
    let mut without_glow = masking();
    without_glow.masks_mut().set("Glow", false);
    let mut r1 = r0.clone();
    r1.masks[0].adjust.exposure = 1.;
    let mut r2 = r1.clone();
    r2.masks[1].adjust.exposure = 2.;
    let mut step = without_glow.changed(&r0, &r1);
    step.add(&masking().changed(&r1, &r2));
    let target = [
        mask("Vignette", vec![radial(0.4)], 0.),
        mask("Glow", vec![radial(0.1)], 0.),
    ];
    let out = sync(&r2.masks, &target, &step);
    assert_eq!(out.recipe.masks[0].adjust.exposure, 1.);
    assert_eq!(out.recipe.masks[1].adjust.exposure, 2.);
}

/// Two masks of one name deleted from every photo in joined steps take two
/// from each target, as the steps would apart.
#[test]
fn joined_deletes_of_one_name_take_as_many() {
    let target = [
        mask("A", vec![radial(0.4)], 0.),
        mask("A", vec![radial(0.1)], 0.),
        mask("Face", vec![brush()], 0.),
    ];
    let mut step = deleting("A");
    step.add(&deleting("A"));
    let out = sync(&[], &target, &step);
    assert_eq!(names(&out.recipe.masks), ["Face"]);
}

/// A rename and then a new mask under the old name, joined into one batch,
/// rename the target's mask and add the new one: the new mask doesn't take
/// the place just renamed.
#[test]
fn a_new_mask_under_a_renamed_masks_old_name_is_added() {
    let mut a = mask("A", vec![radial(0.5)], 0.);
    a.id = id(1);
    let r0 = Recipe {
        masks: vec![a],
        ..Default::default()
    };
    let mut r1 = r0.clone();
    r1.masks[0].name = "B".into();
    let mut r2 = r1.clone();
    let mut new = mask("A", vec![radial(0.2)], 1.);
    new.id = id(2);
    r2.masks.push(new);
    let target = [mask("A", vec![radial(0.4)], 0.)];
    let mut step = masking().changed(&r0, &r1);
    step.add(&masking().changed(&r1, &r2));
    let out = sync(&r2.masks, &target, &step);
    let exposures: Vec<(String, f32)> = out
        .recipe
        .masks
        .iter()
        .map(|m| (m.name.clone(), m.adjust.exposure))
        .collect();
    assert_eq!(exposures, [("B".to_string(), 0.), ("A".to_string(), 1.)]);
    assert_eq!(out.recipe.masks[0].components, target[0].components);
}

/// Of repeated names on the source, each mask goes to the target's mask of
/// that name in turn, and one the target has no more of is added: none
/// overwrites another.
#[test]
fn repeated_source_names_each_go_to_their_own() {
    let first = mask("A", vec![radial(0.5)], 1.);
    let second = mask("A", vec![radial(0.2)], 2.);
    let out = sync(
        &[first.clone(), second.clone()],
        &[mask("A", vec![radial(0.4)], 0.)],
        &masking(),
    );
    assert_eq!(out.recipe.masks, [first.clone(), second.clone()]);
    assert_eq!(
        outcomes(&out),
        [("A", MaskOutcome::Replaced), ("A", MaskOutcome::Added)]
    );
    let out = sync(
        &[first.clone(), second.clone()],
        &[
            mask("A", vec![radial(0.4)], 0.),
            mask("A", vec![radial(0.1)], 0.),
        ],
        &masking(),
    );
    assert_eq!(out.recipe.masks, [first, second]);
}

/// A mask duplicated twice gives two copies of one name: the second copy is
/// new, and Auto Sync sends it, rather than taking it for the first copy.
#[test]
fn a_second_copy_of_one_name_is_sent_as_new() {
    let mut a = mask("A", vec![radial(0.5)], 0.);
    a.id = id(1);
    let mut first = mask("A copy", vec![radial(0.5)], 0.);
    first.id = id(2);
    let before = Recipe {
        masks: vec![a.clone(), first.clone()],
        ..Default::default()
    };
    let mut second = first.clone();
    second.id = id(3);
    let after = Recipe {
        masks: vec![a, second, first],
        ..Default::default()
    };
    let step = masking().changed(&before, &after);
    assert!(step.contains(SettingGroup::Masking));
    let target = [
        mask("A", vec![radial(0.5)], 0.),
        mask("A copy", vec![radial(0.5)], 0.),
    ];
    let out = sync(&after.masks, &target, &step);
    assert_eq!(outcomes(&out), [("A copy", MaskOutcome::Added)]);
    assert_eq!(names(&out.recipe.masks), ["A", "A copy", "A copy"]);
}

/// Of two masks of one name on both photos, a change to the second source
/// mask goes to the second target mask, though the first doesn't go.
#[test]
fn a_change_to_the_second_of_a_repeated_name_goes_to_the_second() {
    let mut first = mask("Face", vec![radial(0.5)], 0.);
    first.id = id(1);
    let mut second = mask("Face", vec![radial(0.2)], 0.);
    second.id = id(2);
    let before = Recipe {
        masks: vec![first, second],
        ..Default::default()
    };
    let mut after = before.clone();
    after.masks[1].adjust.exposure = 1.;
    let step = masking().changed(&before, &after);
    let target = [
        mask("Face", vec![radial(0.4)], 0.3),
        mask("Face", vec![radial(0.1)], 0.),
    ];
    let out = sync(&after.masks, &target, &step);
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(out.recipe.masks[1].adjust.exposure, 1.);
    assert_eq!(out.recipe.masks[1].components, target[1].components);

    // Whole, a mask that stays on its photo keeps its own match too.
    let object = mask("Face", vec![raster('o', Some(FEATURE_OBJECT))], 0.);
    let gradient = mask("Face", vec![radial(0.7)], 2.);
    let out = sync(&[object, gradient.clone()], &target, &masking());
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(out.recipe.masks[1].components, gradient.components);
}

/// A rename to a name the target uses for another mask, where the target
/// has no mask of the old name, replaces that mask whole: its parts were
/// never this mask's.
#[test]
fn a_rename_the_target_cant_follow_goes_whole() {
    let mut b = mask("B", vec![radial(0.5)], 1.);
    b.id = id(1);
    let before = Recipe {
        masks: vec![b],
        ..Default::default()
    };
    let mut renamed = before.clone();
    renamed.masks[0].name = "A".into();
    let step = masking().changed(&before, &renamed);
    let target = [mask("A", vec![brush()], 0.)];
    let out = sync(&renamed.masks, &target, &step);
    assert_eq!(outcomes(&out), [("A", MaskOutcome::Replaced)]);
    assert_eq!(out.recipe.masks[0].components, renamed.masks[0].components);
    assert_eq!(out.recipe.masks[0].adjust.exposure, 1.);
}

/// Deleting an unnamed mask moves the name the next of its kind shows up
/// ("Radial Gradient 2" becomes "Radial Gradient"): that is no rename, and
/// nothing goes to the other photos.
#[test]
fn an_unnamed_mask_whose_shown_name_moves_up_is_not_sent() {
    let mut first = mask("", vec![radial(0.5)], 0.);
    first.id = id(1);
    let mut second = mask("", vec![radial(0.2)], 0.);
    second.id = id(2);
    let before = Recipe {
        masks: vec![first, second],
        ..Default::default()
    };
    let mut after = before.clone();
    after.masks.remove(0);
    assert_ne!(names(&before.masks)[1], names(&after.masks)[0]);
    assert!(
        !masking()
            .changed(&before, &after)
            .contains(SettingGroup::Masking)
    );
}

/// Two masks of one name replaced on one photo count that photo once.
#[test]
fn a_tally_counts_each_photo_once_per_mask_name() {
    let report = |outcome| MaskReport {
        name: "Vignette".into(),
        outcome,
    };
    let mut tally = MaskTally::default();
    tally.add(&[report(MaskOutcome::Replaced), report(MaskOutcome::Replaced)]);
    tally.add(&[report(MaskOutcome::Replaced)]);
    assert_eq!(tally.sentences(true), ["Vignette replaced on 2 photos"]);
}

/// Renaming a mask left out of the scope doesn't reach the targets' mask of
/// its old name: under its new name, taken in, it goes as a mask of its own.
#[test]
fn renaming_a_mask_left_out_leaves_the_targets_one_alone() {
    let mut sky = mask("Sky", vec![radial(0.5)], 1.);
    sky.id = id(1);
    let before = Recipe {
        masks: vec![sky],
        ..Default::default()
    };
    let mut renamed = before.clone();
    renamed.masks[0].name = "Clouds".into();
    let mut scope = masking();
    scope.masks_mut().set("Sky", false);
    let step = scope.changed(&before, &renamed);
    let target = [mask("Sky", vec![radial(0.4)], 0.)];
    let out = sync(&renamed.masks, &target, &step);
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(names(&out.recipe.masks), ["Sky", "Clouds"]);
    assert_eq!(outcomes(&out), [("Clouds", MaskOutcome::Added)]);
}

/// A target's mask picked with clicks (Object) isn't replaced whole by a
/// source mask of its name: its picks can't be made again from here. Its
/// settings still go, its own parts kept.
#[test]
fn a_targets_mask_picked_with_clicks_is_not_replaced_whole() {
    let gradient = mask("Face", vec![radial(0.5)], 1.);
    let target = [mask("Face", vec![raster('o', Some(FEATURE_OBJECT))], 0.)];
    let out = sync(std::slice::from_ref(&gradient), &target, &masking());
    assert_eq!(out.recipe.masks, target);
    assert_eq!(
        outcomes(&out),
        [("Face", MaskOutcome::LeftOff(LeftOff::PickedThere))]
    );

    let mut face = gradient;
    face.id = id(1);
    let before = Recipe {
        masks: vec![face],
        ..Default::default()
    };
    let mut lighter = before.clone();
    lighter.masks[0].adjust.exposure = 2.;
    let step = masking().changed(&before, &lighter);
    let out = sync(&lighter.masks, &target, &step);
    assert_eq!(out.recipe.masks[0].components, target[0].components);
    assert_eq!(out.recipe.masks[0].adjust.exposure, 2.);
}

/// Made and then deleted from all, in one batch, a mask the targets never had
/// deletes nothing: the target's own mask of its name stays.
#[test]
fn a_mask_made_and_deleted_in_one_batch_deletes_nothing() {
    let r0 = Recipe::default();
    let mut r1 = r0.clone();
    let mut new = mask("Radial Gradient", vec![radial(0.2)], 0.5);
    new.id = id(1);
    r1.masks.push(new);
    let mut step = masking().changed(&r0, &r1);
    let mut gone = masking();
    *gone.masks_mut() = MaskChoice::default().deleting(&r1.masks, &r0.masks, "Radial Gradient");
    step.add(&gone);
    let target = [mask("Radial Gradient", vec![radial(0.5)], -1.)];
    let out = sync(&r0.masks, &target, &step);
    assert_eq!(out.recipe.masks, target);
}

/// Made and then renamed, in one batch, a mask has no old name on the
/// targets: their mask of the name it was made under stays.
#[test]
fn a_mask_made_and_renamed_in_one_batch_renames_nothing() {
    let r0 = Recipe::default();
    let mut r1 = r0.clone();
    let mut new = mask("Radial Gradient", vec![radial(0.2)], 0.5);
    new.id = id(1);
    r1.masks.push(new);
    let mut r2 = r1.clone();
    r2.masks[0].name = "Glow".into();
    let mut step = masking().changed(&r0, &r1);
    step.add(&masking().changed(&r1, &r2));
    let target = [mask("Radial Gradient", vec![radial(0.5)], -1.)];
    let out = sync(&r2.masks, &target, &step);
    assert_eq!(names(&out.recipe.masks), ["Radial Gradient", "Glow"]);
    assert_eq!(out.recipe.masks[0], target[0]);
}

/// A rename to a name the target already has goes to that mask, whole: the
/// target's mask of the old name keeps its name, so no two share one.
#[test]
fn a_rename_to_a_name_the_target_has_goes_to_that_mask() {
    let mut a = mask("A", vec![radial(0.5)], 1.);
    a.id = id(1);
    let before = Recipe {
        masks: vec![a],
        ..Default::default()
    };
    let mut renamed = before.clone();
    renamed.masks[0].name = "B".into();
    let step = masking().changed(&before, &renamed);
    let target = [
        mask("A", vec![radial(0.4)], 0.),
        mask("B", vec![brush()], 0.),
    ];
    let out = sync(&renamed.masks, &target, &step);
    assert_eq!(names(&out.recipe.masks), ["A", "B"]);
    assert_eq!(out.recipe.masks[0], target[0]);
    assert_eq!(out.recipe.masks[1].components, renamed.masks[0].components);
}

/// Delete from All leaves a target's mask picked with clicks there: it was
/// never a copy of the source's.
#[test]
fn delete_from_all_leaves_a_targets_mask_picked_with_clicks() {
    let target = [mask("B", vec![raster('o', Some(FEATURE_OBJECT))], 0.)];
    let out = sync(&[], &target, &deleting("B"));
    assert_eq!(out.recipe.masks, target);
    assert_eq!(
        outcomes(&out),
        [("B", MaskOutcome::LeftOff(LeftOff::PickedThere))]
    );
}

/// Syncing a Background mask onto a target that already has a Subject mask
/// reuses that Subject raster (with Background's inversion and adjustments)
/// without needing to run the model again.
#[test]
fn background_reuses_targets_subject_raster_from_another_mask() {
    let mut background = mask("Background", vec![raster('a', Some(FEATURE_SUBJECT))], 0.);
    background.components[0].invert = true;
    background.adjust.temperature = -0.25;
    let target = [mask(
        "Subject",
        vec![raster('b', Some(FEATURE_SUBJECT))],
        0.5,
    )];
    let frames = Frames {
        source: Some(1.5),
        target: Some(1.5),
    };
    assert!(needed_features(&[background.clone()], &target, masking().masks(), frames).is_empty());
    let out = sync(&[background], &target, &masking());
    assert_eq!(names(&out.recipe.masks), ["Subject", "Background"]);
    assert_eq!(
        out.recipe.masks[1].components[0].shape,
        target[0].components[0].shape
    );
    assert!(out.recipe.masks[1].components[0].invert);
    assert_eq!(out.recipe.masks[1].adjust.temperature, -0.25);
    assert_eq!(outcomes(&out), [("Background", MaskOutcome::Added)]);
}

/// `needed_features` asks only for features that will actually be transferred
/// and cannot be reused from the target.
#[test]
fn needed_features_respects_reuse_left_out_frame_shape_and_room() {
    let mut bg = mask("Background", vec![raster('a', Some(FEATURE_SUBJECT))], 0.);
    bg.components[0].invert = true;
    let sky = mask("Sky", vec![raster('b', Some(FEATURE_SKY))], 0.2);
    let obj = mask("Object", vec![raster('c', Some(FEATURE_OBJECT))], 0.3);
    let same = Frames {
        source: Some(1.5),
        target: Some(1.5),
    };
    let diff = Frames {
        source: Some(1.5),
        target: Some(1.0),
    };

    // Empty target needs both Subject and Sky, never Object.
    assert_eq!(
        needed_features(
            &[bg.clone(), sky.clone(), obj],
            &[],
            masking().masks(),
            same
        ),
        vec![FEATURE_SKY, FEATURE_SUBJECT]
    );

    // Leaving Background out of the choice asks only for Sky.
    let mut only_sky = masking();
    only_sky.masks_mut().set("Background", false);
    assert_eq!(
        needed_features(&[bg.clone(), sky], &[], only_sky.masks(), same),
        vec![FEATURE_SKY]
    );

    // A compound Background + Brush on a different frame shape will be left off
    // for FrameShape, so it should not trigger Subject inference.
    let compound = mask(
        "Background",
        vec![raster('a', Some(FEATURE_SUBJECT)), brush()],
        0.,
    );
    assert!(needed_features(&[compound], &[], masking().masks(), diff).is_empty());

    // A full target (MAX_GROUPS) has no room to add Background.
    let full: Vec<MaskGroup> = (0..MAX_GROUPS)
        .map(|i| mask(&format!("M{i}"), vec![radial(0.5)], 0.))
        .collect();
    assert!(needed_features(&[bg.clone()], &full, masking().masks(), same).is_empty());

    // With one slot left, two tentative model masks both stay eligible so a
    // failed first detection still lets the second take the slot; a concrete
    // non-model mask before them consumes the slot immediately.
    let almost_full: Vec<MaskGroup> = (0..MAX_GROUPS - 1)
        .map(|i| mask(&format!("M{i}"), vec![radial(0.5)], 0.))
        .collect();
    let sky2 = mask("Sky", vec![raster('b', Some(FEATURE_SKY))], 0.2);
    assert_eq!(
        needed_features(&[bg.clone(), sky2], &almost_full, masking().masks(), same),
        vec![FEATURE_SKY, FEATURE_SUBJECT]
    );
    let grad = mask("Radial Gradient", vec![radial(0.2)], 0.1);
    assert!(needed_features(&[grad, bg], &almost_full, masking().masks(), same).is_empty());

    // On a full target with a matched slot `X`, two repeated-name model masks
    // (`Sky` then `Subject`, both named `X`) both stay eligible so if `Sky`
    // returns Empty, `Subject` still gets generated and replaces `X`.
    let mut full_with_x: Vec<MaskGroup> = (0..MAX_GROUPS - 1)
        .map(|i| mask(&format!("M{i}"), vec![radial(0.5)], 0.))
        .collect();
    full_with_x.push(mask("X", vec![radial(0.5)], 0.));
    let sky_x = mask("X", vec![raster('b', Some(FEATURE_SKY))], 0.2);
    let subj_x = mask("X", vec![raster('a', Some(FEATURE_SUBJECT))], 0.3);
    assert_eq!(
        needed_features(&[sky_x, subj_x], &full_with_x, masking().masks(), same),
        vec![FEATURE_SKY, FEATURE_SUBJECT]
    );

    // A compound mask with two components of the same feature (e.g. Add Subject
    // minus Subtract Subject) cannot share one automatic raster, so it neither
    // requests Subject nor collapses both components to a single raster.
    let mut sub_subject = MaskComponent::new(raster('d', Some(FEATURE_SUBJECT)));
    sub_subject.op = crate::model::masks::MaskOp::Subtract;
    let two_subjects = MaskGroup {
        name: "Two Subjects".into(),
        components: vec![
            MaskComponent::new(raster('a', Some(FEATURE_SUBJECT))),
            sub_subject,
        ],
        ..Default::default()
    };
    let target_with_one = [mask(
        "Subject",
        vec![raster('b', Some(FEATURE_SUBJECT))],
        0.,
    )];
    assert!(
        needed_features(
            std::slice::from_ref(&two_subjects),
            &target_with_one,
            masking().masks(),
            same
        )
        .is_empty()
    );
    let mut generated = BTreeMap::new();
    generated.insert(
        FEATURE_SUBJECT,
        GeneratedRaster::Ready(BitmapMask {
            id: format!("sha256:{}", "7".repeat(64)),
            width: 4,
            height: 4,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: FEATURE_SUBJECT.into(),
                model: "m".into(),
                input: "i".into(),
            }),
        }),
    );
    let (merged, reports) = merge(
        &[two_subjects],
        &target_with_one,
        masking().masks(),
        same,
        &generated,
    );
    assert_eq!(merged, target_with_one);
    assert_eq!(
        reports,
        vec![MaskReport {
            name: "Two Subjects".into(),
            outcome: MaskOutcome::LeftOff(LeftOff::NeedsModel("Subject")),
        }]
    );

    // Putting a single Sky component before two Subject components must not
    // request Sky when the later repeated Subject makes the mask untransferable.
    let sky_plus_two_subjects = MaskGroup {
        name: "Sky and Two Subjects".into(),
        components: vec![
            MaskComponent::new(raster('b', Some(FEATURE_SKY))),
            MaskComponent::new(raster('a', Some(FEATURE_SUBJECT))),
            MaskComponent::new(raster('d', Some(FEATURE_SUBJECT))),
        ],
        ..Default::default()
    };
    assert!(needed_features(&[sky_plus_two_subjects], &[], masking().masks(), same).is_empty());
}

/// Supplied generated rasters populate Ready masks, report NothingFound on
/// Empty, and fall back to NeedsModel on Unavailable.
#[test]
fn generated_rasters_populate_ready_report_empty_and_unavailable() {
    let mut bg = mask(
        "Background",
        vec![raster('a', Some(FEATURE_SUBJECT)), radial(0.5)],
        0.,
    );
    bg.components[0].invert = true;
    bg.adjust.temperature = -0.3;
    let sky = mask("Sky", vec![raster('b', Some(FEATURE_SKY))], 0.4);
    let frames = Frames {
        source: Some(1.5),
        target: Some(1.5),
    };

    let target_subject = BitmapMask {
        id: format!("sha256:{}", "9".repeat(64)),
        width: 8,
        height: 6,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_SUBJECT.into(),
            model: "test-model".into(),
            input: "1234567890abcdef".into(),
        }),
    };
    let mut generated = BTreeMap::new();
    generated.insert(
        FEATURE_SUBJECT,
        GeneratedRaster::Ready(target_subject.clone()),
    );
    generated.insert(FEATURE_SKY, GeneratedRaster::Empty);

    let (masks, reports) = merge(
        &[bg.clone(), sky],
        &[],
        masking().masks(),
        frames,
        &generated,
    );
    assert_eq!(names(&masks), ["Background"]);
    assert_eq!(
        masks[0].components[0].shape,
        MaskShape::Bitmap(target_subject)
    );
    assert!(masks[0].components[0].invert);
    assert_eq!(masks[0].components[1].shape, radial(0.5));
    assert_eq!(masks[0].adjust.temperature, -0.3);
    assert_eq!(
        reports,
        vec![
            MaskReport {
                name: "Background".into(),
                outcome: MaskOutcome::Added,
            },
            MaskReport {
                name: "Sky".into(),
                outcome: MaskOutcome::LeftOff(LeftOff::NothingFound("Sky")),
            },
        ]
    );

    let mut tally = MaskTally::default();
    tally.add(&reports);
    assert_eq!(
        tally.sentences(true),
        vec![
            "Background added to 1 photo".to_string(),
            "Sky left off 1 photo (no Sky found)".to_string(),
        ]
    );

    // Unavailable reports NeedsModel.
    let mut unavail = BTreeMap::new();
    unavail.insert(FEATURE_SUBJECT, GeneratedRaster::Unavailable);
    let (masks, reports) = merge(&[bg], &[], masking().masks(), frames, &unavail);
    assert!(masks.is_empty());
    assert_eq!(
        reports,
        vec![MaskReport {
            name: "Background".into(),
            outcome: MaskOutcome::LeftOff(LeftOff::NeedsModel("Subject")),
        }]
    );
}

/// Mask Color Grading transfers through Sync Now / Paste (whole mask) and Auto
/// Sync (settings-only change keeps the target's own mask geometry).
#[test]
fn mask_color_grading_transfers_through_sync_paste_and_auto_sync() {
    use crate::model::color_grading::ColorGrading;
    let grading = ColorGrading {
        shadows: [210. / 360., 0.4, -0.15],
        midtones: [35. / 360., 0.2, 0.05],
        highlights: [50. / 360., 0.3, 0.1],
        global: [0., 0., -0.05],
        blending: 0.75,
        balance: -0.2,
    };
    let mut source_before = mask("Sky", vec![radial(0.2)], 0.2);
    source_before.id = Some(MaskId::new(1, std::num::NonZeroU64::new(1).unwrap()));
    let mut source_after = source_before.clone();
    source_after.adjust.grading = grading;

    let target = mask("Sky", vec![radial(0.8)], 0.);

    // Sync Now / Paste transfers the full mask including its Color Grading.
    let pasted = sync(
        std::slice::from_ref(&source_after),
        std::slice::from_ref(&target),
        &masking(),
    );
    assert_eq!(pasted.recipe.masks[0].adjust.grading, grading);
    assert_eq!(pasted.recipe.masks[0].components, source_after.components);

    // Auto Sync detects the grading change as a settings-only edit and updates
    // the target's grading while keeping the target's own shape.
    let mut auto_sel = masking();
    let changed = auto_sel
        .masks()
        .changed(
            std::slice::from_ref(&source_before),
            std::slice::from_ref(&source_after),
        )
        .expect("grading change detected by Auto Sync");
    *auto_sel.masks_mut() = changed;
    let synced = sync(
        std::slice::from_ref(&source_after),
        std::slice::from_ref(&target),
        &auto_sel,
    );
    assert_eq!(synced.recipe.masks[0].adjust.grading, grading);
    assert_eq!(synced.recipe.masks[0].components, target.components);
}
