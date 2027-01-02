//! The version a saved recipe is written with, and the migration of older ones.
//! Catalog edits, native presets and legacy sidecars all save recipes this way.
//!
//! This module also owns the settings earlier releases used to choose how a recipe
//! rendered ([`OBSOLETE_SETTINGS`]). Every recipe now renders with the one engine,
//! so they are dropped wherever a recipe enters: reading any `Recipe` (catalog
//! edits, History, snapshots, presets, sidecars, the session) leaves them out of its
//! unknown settings, and the catalog's upgrade removes them from the stored rows.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeMap;

/// The version written, for every recipe: the first rendered by the one engine.
/// Releases before it read up to [`BEFORE_ONE_ENGINE`] and refuse anything newer,
/// so they never render a recipe with the operators it no longer chooses.
pub const SCHEMA: u32 = 11;
/// The newest version the releases before the one engine read. Look Amounts,
/// RGB-table looks and matrix-profile signatures were written as 8, 9 and 10.
pub const BEFORE_ONE_ENGINE: u32 = 10;
/// The version a recipe holding a Lensfun lens choice is written as (chosen, switched
/// off or unresolved alike): releases before Lensfun read up to [`SCHEMA`] and refuse
/// it, keeping it "preserved without changes" rather than rendering or saving it
/// without its lens. Every other recipe stays [`SCHEMA`], so they still read it.
pub const LENSFUN_SCHEMA: u32 = 12;
/// The version a recipe with AI Denoise on, or its Amount moved from the default, is
/// written as: releases before it read up to [`LENSFUN_SCHEMA`] and refuse it rather
/// than render it without AI Denoise (or drop the setting when saving). Every other
/// recipe keeps its version.
pub const AI_DENOISE_SCHEMA: u32 = 13;
/// The version a recipe with HDR editing on is written as: releases before it read up
/// to [`AI_DENOISE_SCHEMA`] and refuse it rather than render it as SDR (or drop the
/// setting when saving). HDR values kept while HDR is off don't need it: those
/// releases keep them as unknown settings and render the edit as it should.
pub const HDR_SCHEMA: u32 = 14;
/// The version a recipe holding an AI Remove spot (a generated patch) is written
/// as: releases before it read up to [`HDR_SCHEMA`] and refuse it rather than
/// drop the spot, whose pixels they can't render, when saving.
pub const GENERATED_SPOTS_SCHEMA: u32 = 15;
/// The version a recipe with a Color Range area sample (a dragged box) is written
/// as: releases before it read up to [`GENERATED_SPOTS_SCHEMA`] and refuse it
/// rather than fail to read the mask or save it without the area.
pub const AREA_SAMPLES_SCHEMA: u32 = 16;
/// The version a recipe with a mid-stack mask inversion (`invert_after`) is
/// written as: releases before it read up to [`AREA_SAMPLES_SCHEMA`] and refuse
/// it rather than fail to read the mask component.
pub const MASK_INVERT_AFTER_SCHEMA: u32 = 17;
/// The version a recipe using AI Film Dust Removal (a persisted dust map or
/// non-default setting) is written as in saved envelopes (native presets,
/// legacy sidecars, CLI `--recipe`): releases before it read up to
/// [`MASK_INVERT_AFTER_SCHEMA`] and refuse it rather than drop the dust map or
/// render without healing. Version-7 catalogs write recipes without an
/// envelope; earlier 0.12.x builds preserve `film_dust` in `Recipe::unknown`
/// and render the scan untreated.
pub const FILM_DUST_SCHEMA: u32 = 18;
/// The version a recipe holding global or masked extension filters, or the
/// Filters panel switched off, is written as: releases before extension filters
/// read up to [`FILM_DUST_SCHEMA`] and refuse it rather than render without the
/// filters.
pub const EXTENSION_FILTERS_SCHEMA: u32 = 19;
/// The version a recipe holding non-default mask Color Grading is written as in
/// saved envelopes (native presets, legacy sidecars, CLI `--recipe`): releases
/// before mask Color Grading read up to [`EXTENSION_FILTERS_SCHEMA`] and refuse
/// it rather than fail to read or silently drop the grading. Version-7 catalogs
/// store masks in `local_edits` without an envelope, and [`LocalAdjust`](crate::model::masks::LocalAdjust)
/// uses `#[serde(deny_unknown_fields)]`, so earlier v7 catalog readers fail
/// closed and preserve the edit untouched rather than dropping `"grading"`.
pub const MASK_COLOR_GRADING_SCHEMA: u32 = 20;
/// The version a recipe holding non-default mask point curves or local Refine
/// Saturation is written as: releases before mask curves read up to
/// [`MASK_COLOR_GRADING_SCHEMA`] and refuse it rather than failing on the
/// unknown `curves` field in `MaskGroup` (`deny_unknown_fields`).
pub const LOCAL_CURVES_SCHEMA: u32 = 21;
/// The version a recipe with AI Upscale enabled is written as in saved envelopes
/// (native presets, legacy sidecars, CLI `--recipe`): releases before AI Upscale
/// read up to [`LOCAL_CURVES_SCHEMA`] and refuse it rather than rendering at 1×
/// or dropping the switch when saving. Version-7 catalogs store recipes without
/// an envelope; earlier builds preserve `"ai_upscale"` in `Recipe::unknown` and
/// render at 1×.
pub const AI_UPSCALE_SCHEMA: u32 = 22;
/// The version a recipe whose point curves have points above white is written as:
/// releases before those read up to [`AI_UPSCALE_SCHEMA`] and refuse it rather than
/// fail on a point they call invalid.
pub const EXTENDED_CURVES_SCHEMA: u32 = 23;
/// The version a recipe holding a Depth Range mask component is written as:
/// releases before Depth Range read up to [`EXTENDED_CURVES_SCHEMA`] and refuse
/// it rather than failing to read the unknown `MaskShape::DepthRange` variant.
pub const DEPTH_RANGE_SCHEMA: u32 = 24;
/// The version a recipe with an Entire Image mask component is written as in
/// saved envelopes (native presets, legacy sidecars, CLI `--recipe`): releases
/// before it read up to [`DEPTH_RANGE_SCHEMA`] and refuse it rather than fail
/// on the unknown [`MaskShape`](crate::model::masks::MaskShape). Version-7
/// catalogs store masks without an envelope; their earlier readers fail to read
/// the mask and keep the edit's rows as stored.
pub const ENTIRE_IMAGE_SCHEMA: u32 = 25;
/// The version a recipe with a mask that has a light of its own
/// ([`MaskWhiteBalance`](crate::model::masks::MaskWhiteBalance)) is written as in saved
/// envelopes: releases before it read up to [`ENTIRE_IMAGE_SCHEMA`] and refuse it rather
/// than render the mask without its light. In a catalog, which stores masks without an
/// envelope, they fail on the unknown `white_balance` field
/// ([`LocalAdjust`](crate::model::masks::LocalAdjust) denies unknown fields) and
/// preserve the edit untouched.
pub const MASK_WHITE_BALANCE_SCHEMA: u32 = 26;
/// The version a recipe with Point Color swatches or Grain in a mask is written as in
/// saved envelopes: releases before them read up to [`MASK_WHITE_BALANCE_SCHEMA`] and
/// refuse it rather than render the mask without them. In a catalog they fail on the
/// unknown `point_colors` or `grain` field and preserve the edit untouched, as for
/// [`MASK_WHITE_BALANCE_SCHEMA`].
pub const MASK_POINT_COLOR_GRAIN_SCHEMA: u32 = 27;
/// The newest version this release reads.
pub const NEWEST: u32 = MASK_POINT_COLOR_GRAIN_SCHEMA;

/// The version to save `recipe` as: the newest any of its settings needs.
pub fn schema_for(recipe: &super::recipe::Recipe) -> u32 {
    if recipe.uses_mask_point_color_or_grain() {
        MASK_POINT_COLOR_GRAIN_SCHEMA
    } else if recipe.uses_mask_white_balance() {
        MASK_WHITE_BALANCE_SCHEMA
    } else if recipe.uses_entire_image_mask() {
        ENTIRE_IMAGE_SCHEMA
    } else if recipe.uses_depth_range() {
        DEPTH_RANGE_SCHEMA
    } else if recipe.uses_extended_curves() {
        EXTENDED_CURVES_SCHEMA
    } else if !recipe.ai_upscale.is_default() {
        AI_UPSCALE_SCHEMA
    } else if recipe.uses_local_curves() {
        LOCAL_CURVES_SCHEMA
    } else if recipe.uses_mask_color_grading() {
        MASK_COLOR_GRADING_SCHEMA
    } else if recipe.uses_extension_filters() {
        EXTENSION_FILTERS_SCHEMA
    } else if recipe.uses_film_dust() {
        FILM_DUST_SCHEMA
    } else if recipe.uses_mask_invert_after() {
        MASK_INVERT_AFTER_SCHEMA
    } else if recipe.uses_area_samples() {
        AREA_SAMPLES_SCHEMA
    } else if recipe.uses_generated() {
        GENERATED_SPOTS_SCHEMA
    } else if recipe.uses_hdr() {
        HDR_SCHEMA
    } else if !recipe.ai_denoise.is_default() {
        AI_DENOISE_SCHEMA
    } else if recipe.uses_lensfun() {
        LENSFUN_SCHEMA
    } else {
        SCHEMA
    }
}

/// Recipe settings of earlier releases that chose a rendering engine or an
/// operator for a control (the process version, five opt-in flags and the
/// eighteen per-control operator choices), and `preset_settings`, the copy of an
/// applied XMP preset's settings recipes kept and nothing read. They mean nothing to
/// the one engine and are dropped; every other setting, known or not, is kept.
pub const OBSOLETE_SETTINGS: &[&str] = &[
    "preset_settings",
    "engine",
    "profile_tone",
    "wide_gamut_curves",
    "reference_curves",
    "reference_color",
    "reference_calibration",
    "grain_model",
    "clarity_model",
    "texture_model",
    "sharpening_model",
    "parametric_model",
    "contrast_model",
    "lens_vignette_model",
    "retouch_model",
    "grading_model",
    "mixer_model",
    "saturation_model",
    "vibrance_model",
    "black_white_model",
    "calibration_model",
    "whites_model",
    "white_balance_model",
    "gamut_model",
    "noise_model",
];

/// Writes `recipe` inside a saved envelope (a native preset, a legacy sidecar):
/// inline, with an empty `preset_settings`, which every release before its removal
/// requires of a recipe it reads. A catalog's stored form leaves it out
/// ([`crate::model::stored_recipe`]): no release that reads a catalog's recipes
/// opens a catalog of that format.
pub fn serialize_envelope_recipe<S: serde::Serializer>(
    recipe: &super::recipe::Recipe,
    s: S,
) -> Result<S::Ok, S::Error> {
    /// The recipe as it serializes, written exactly as before, then the empty map.
    #[derive(serde::Serialize)]
    struct Envelope<'a> {
        #[serde(flatten)]
        recipe: &'a super::recipe::Recipe,
        preset_settings: Empty,
    }
    #[derive(serde::Serialize)]
    struct Empty {}
    serde::Serialize::serialize(
        &Envelope {
            recipe,
            preset_settings: Empty {},
        },
        s,
    )
}

/// `recipe` whole in its saved envelope, inline, at the version its settings
/// need ([`schema_for`]): what a legacy sidecar holds, and what
/// [`from_text`] reads back.
pub fn to_text(recipe: &super::recipe::Recipe) -> String {
    #[derive(serde::Serialize)]
    struct Saved<'a> {
        schema: u32,
        pipeline: u32,
        #[serde(serialize_with = "serialize_envelope_recipe")]
        recipe: &'a super::recipe::Recipe,
    }
    let schema = schema_for(recipe);
    serde_json::to_string(&Saved {
        schema,
        pipeline: schema,
        recipe,
    })
    .expect("a recipe serializes")
}

/// A recipe in its saved envelope ([`to_text`]), of this release or an
/// earlier one, brought up to date ([`migrate_recipe`]).
pub fn from_text(text: &str) -> Result<super::recipe::Recipe> {
    let mut value: serde_json::Value = serde_json::from_str(text)?;
    migrate_recipe(&mut value)?;
    Ok(serde_json::from_value(value["recipe"].take())?)
}

/// Whether `key` is one of the [`OBSOLETE_SETTINGS`].
pub fn is_obsolete(key: &str) -> bool {
    OBSOLETE_SETTINGS.contains(&key)
}

/// Removes the [`OBSOLETE_SETTINGS`] from a recipe object; whether it had any.
pub fn drop_obsolete_settings(recipe: &mut serde_json::Map<String, serde_json::Value>) -> bool {
    let before = recipe.len();
    recipe.retain(|key, _| !is_obsolete(key));
    recipe.len() != before
}

/// A recipe stored as JSON text without its [`OBSOLETE_SETTINGS`]; `None` when it
/// has none, or is not a recipe this release reads (a damaged edit, such as one
/// giving a setting twice, stays as it is, protected, rather than made readable).
pub fn recipe_text_without_obsolete_settings(text: &str) -> Option<String> {
    serde_json::from_str::<super::recipe::Recipe>(text).ok()?;
    let serde_json::Value::Object(mut recipe) = serde_json::from_str(text).ok()? else {
        return None;
    };
    drop_obsolete_settings(&mut recipe).then(|| serde_json::Value::Object(recipe).to_string())
}

/// Reads a recipe's unknown settings, leaving out the [`OBSOLETE_SETTINGS`]
/// (`Recipe::unknown`'s deserializer).
pub(crate) fn unknown_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, serde_json::Value>, D::Error> {
    let mut unknown = BTreeMap::<String, serde_json::Value>::deserialize(d)?;
    // A stored recipe's reference to its look's settings, which reading resolves and
    // the next save writes again from the profile (`stored_recipe`).
    unknown.retain(|key, _| !is_obsolete(key) && key != super::stored_recipe::LOOK_SOURCE);
    Ok(unknown)
}

/// Whether a reader of versions up to `newest` reads the envelope in `value`: this
/// release with [`NEWEST`], the releases before Lensfun with [`SCHEMA`], those before
/// the one engine with
/// [`BEFORE_ONE_ENGINE`] (their check, exactly).
pub fn reads(value: &serde_json::Value, newest: u32) -> bool {
    let schema = value["schema"].as_u64();
    // Development builds of the retouch tools wrote 7 with the spots and masks
    // inside the recipe; they load as they are.
    schema.is_some_and(|s| (1..=u64::from(newest)).contains(&s))
        && value["pipeline"].as_u64() == schema
}

/// Checks a saved envelope (`schema`, `pipeline`, `recipe`) is one this release
/// reads and brings its recipe up to date.
pub fn migrate_recipe(value: &mut serde_json::Value) -> Result<()> {
    ensure!(
        reads(value, NEWEST),
        "Unsupported saved recipe version: preserved without changes"
    );
    let pipeline = value["pipeline"].as_u64();
    let recipe = value
        .get_mut("recipe")
        .and_then(serde_json::Value::as_object_mut)
        .context("Saved recipe must be an object")?;
    if pipeline.is_some_and(|p| p < 3) {
        // The first pipelines saved neither a camera profile in today's form nor
        // sharpening.
        recipe.insert("profile".into(), serde_json::Value::Null);
        recipe.entry("sharpening").or_insert(0.into());
    }
    drop_obsolete_settings(recipe);
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Every version this build reads migrates; recipes keep the settings they
    /// were saved with and render with the one engine.
    #[test]
    fn saved_versions_migrate_without_an_engine() {
        for version in 1..=11 {
            let mut v = serde_json::json!({"schema": version, "pipeline": version, "recipe": {"exposure": 0.5}});
            super::migrate_recipe(&mut v).unwrap();
            assert!(v["recipe"].get("engine").is_none(), "{version}");
            assert_eq!(v["recipe"]["exposure"], 0.5);
        }
        for version in 12..=super::NEWEST {
            let mut v = serde_json::json!({"schema": version, "pipeline": version, "recipe": {}});
            assert!(super::migrate_recipe(&mut v).is_ok());
        }
        let future = super::NEWEST + 1;
        let mut v = serde_json::json!({"schema": future, "pipeline": future, "recipe": {}});
        assert!(super::migrate_recipe(&mut v).is_err());
        let mut v = serde_json::json!({"schema": 5, "pipeline": 6, "recipe": {}});
        assert!(super::migrate_recipe(&mut v).is_err());
    }
    #[test]
    fn depth_range_is_saved_as_its_own_schema_only_when_set() {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, MaskComponent, MaskGroup, MaskShape,
        };
        let plain = crate::model::recipe::Recipe::default();
        assert!(super::schema_for(&plain) < super::DEPTH_RANGE_SCHEMA);

        let mut with_depth = crate::model::recipe::Recipe::default();
        with_depth.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::DepthRange {
                low: 0.1,
                high: 0.6,
                falloff: [0.05, 0.15],
                depth: BitmapMask {
                    id: "deadbeef".repeat(8),
                    width: 64,
                    height: 64,
                    sampling: BITMAP_SAMPLING,
                    source: None,
                },
            })],
            ..Default::default()
        });
        assert_eq!(super::schema_for(&with_depth), super::DEPTH_RANGE_SCHEMA);
        let json = serde_json::to_value(&with_depth).unwrap();
        let mut envelope = serde_json::json!({
            "schema": super::DEPTH_RANGE_SCHEMA,
            "pipeline": super::DEPTH_RANGE_SCHEMA,
            "recipe": json,
        });
        super::migrate_recipe(&mut envelope).unwrap();
        let back: crate::model::recipe::Recipe =
            serde_json::from_value(envelope["recipe"].clone()).unwrap();
        assert!(back.uses_depth_range());
    }
    /// A point curve that goes on above white is saved in a version earlier releases refuse,
    /// and read back as it was; any other keeps its version.
    #[test]
    fn curves_above_white_need_their_own_version() {
        use crate::model::recipe::Recipe;
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        r.curve.points = vec![[0., 0.], [1., 0.9]];
        assert_eq!(super::schema_for(&r), super::HDR_SCHEMA);
        r.curve.points.push([crate::color::curve::TOP; 2]);
        assert_eq!(super::schema_for(&r), super::EXTENDED_CURVES_SCHEMA);
        assert_eq!(
            super::from_text(&super::to_text(&r)).unwrap().curve,
            r.curve
        );
        r.checked().unwrap();
        let mut r = Recipe::default();
        r.effects.channels[2].points = vec![[0., 0.], [0.5, 1.2]];
        assert_eq!(super::schema_for(&r), super::EXTENDED_CURVES_SCHEMA);
        r.checked().unwrap();
        // A mask's curves end at white.
        let mut mask = crate::model::masks::MaskGroup::default();
        mask.curves.master.points = vec![[0., 0.], [0.5, 1.2]];
        assert!(mask.curves.validate().is_err());
    }
    /// A recipe saved by an earlier release, with every setting that chose its engine
    /// or an operator: they are dropped, its sliders and a newer release's setting kept.
    fn earlier_recipe() -> serde_json::Value {
        let mut recipe = serde_json::json!({
            "exposure": 0.5,
            "contrast": -0.25,
            "sharpening": 0.4,
            "effects": {"clarity": 0.3, "grain": 0.2},
            "future_slider": [1, 2],
        });
        let fields = recipe.as_object_mut().unwrap();
        for key in super::OBSOLETE_SETTINGS {
            let value = match *key {
                "engine" => serde_json::json!(3),
                "profile_tone"
                | "wide_gamut_curves"
                | "reference_curves"
                | "reference_color"
                | "reference_calibration" => serde_json::json!(true),
                _ => serde_json::json!("Original"),
            };
            fields.insert((*key).into(), value);
        }
        recipe
    }
    #[test]
    fn the_obsolete_settings_are_the_eighteen_operators_six_selectors_and_the_preset_copy() {
        let models = super::OBSOLETE_SETTINGS
            .iter()
            .filter(|key| key.ends_with("_model"))
            .count();
        assert_eq!((models, super::OBSOLETE_SETTINGS.len()), (18, 25));
        assert!(super::is_obsolete("preset_settings"));
        // None of them is a setting this build reads.
        let known = serde_json::to_value(crate::model::recipe::Recipe::default()).unwrap();
        for key in super::OBSOLETE_SETTINGS {
            assert!(known.get(key).is_none(), "{key}");
        }
    }
    #[test]
    fn reading_any_recipe_drops_the_obsolete_settings_and_keeps_the_rest() {
        use crate::model::recipe::Recipe;
        let r: Recipe = serde_json::from_value(earlier_recipe()).unwrap();
        assert_eq!((r.exposure, r.contrast, r.sharpening), (0.5, -0.25, 0.4));
        assert_eq!((r.effects.clarity, r.effects.grain), (0.3, 0.2));
        assert_eq!(
            r.unknown.keys().collect::<Vec<_>>(),
            ["future_slider"],
            "only the newer release's setting is unknown"
        );
        let saved = serde_json::to_value(&r).unwrap();
        for key in super::OBSOLETE_SETTINGS {
            assert!(saved.get(key).is_none(), "{key} written back");
        }
        assert_eq!(saved["future_slider"], serde_json::json!([1, 2]));
        // A saved envelope of any earlier version migrates the same way.
        for version in 1..=super::BEFORE_ONE_ENGINE {
            let mut v = serde_json::json!({"schema": version, "pipeline": version, "recipe": earlier_recipe()});
            super::migrate_recipe(&mut v).unwrap();
            for key in super::OBSOLETE_SETTINGS {
                assert!(v["recipe"].get(key).is_none(), "{version}: {key}");
            }
            assert_eq!(v["recipe"]["future_slider"], serde_json::json!([1, 2]));
            assert_eq!(v["recipe"]["exposure"], 0.5);
        }
    }
    #[test]
    fn stored_recipe_text_loses_only_the_obsolete_settings() {
        let text = earlier_recipe().to_string();
        let migrated = super::recipe_text_without_obsolete_settings(&text).unwrap();
        let mut expected = earlier_recipe();
        assert!(super::drop_obsolete_settings(
            expected.as_object_mut().unwrap()
        ));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&migrated).unwrap(),
            expected
        );
        // Nothing to change, or nothing it can read: left as it is.
        assert_eq!(
            super::recipe_text_without_obsolete_settings(&migrated),
            None
        );
        assert_eq!(
            super::recipe_text_without_obsolete_settings("{not json"),
            None
        );
        assert_eq!(super::recipe_text_without_obsolete_settings("[1]"), None);
        // Nor one `Recipe` refuses, such as a setting given twice.
        let damaged = r#"{"engine":3,"exposure":0.5,"exposure":1.5}"#;
        assert!(serde_json::from_str::<crate::model::recipe::Recipe>(damaged).is_err());
        assert_eq!(super::recipe_text_without_obsolete_settings(damaged), None);
    }
    /// Every recipe is written as the first version of the one engine, which the
    /// releases before it refuse as newer.
    #[test]
    fn every_recipe_saves_as_a_version_earlier_releases_refuse() {
        let saved =
            serde_json::json!({"schema": super::SCHEMA, "pipeline": super::SCHEMA, "recipe": {}});
        assert!(super::reads(&saved, super::SCHEMA));
        assert!(!super::reads(&saved, super::BEFORE_ONE_ENGINE));
        let earlier = serde_json::json!({"schema": 10, "pipeline": 10, "recipe": {}});
        assert!(super::reads(&earlier, super::BEFORE_ONE_ENGINE));
    }
    #[test]
    fn matrix_profile_signature_round_trips() {
        let m = crate::camera_data::Metadata {
            cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
            dng_matrix_profile_signature: Some("test.profile".into()),
            ..Default::default()
        };
        let r = super::super::recipe::Recipe {
            profile: crate::camera_profiles::open::color(&m).map(std::sync::Arc::new),
            ..Default::default()
        };
        assert!(r.profile.is_some());
        let mut saved =
            serde_json::json!({"schema": super::SCHEMA, "pipeline": super::SCHEMA, "recipe": r});
        super::migrate_recipe(&mut saved).unwrap();
        let back: super::super::recipe::Recipe =
            serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(back, r);
    }

    /// The fields a freshly saved recipe writes, as of schema 6. Releases that read
    /// schema 6 keep fields they don't know, so adding a field is safe only when it
    /// is skipped at its default (`skip_serializing_if`) or when every release that
    /// may still read the file can be shown to tolerate it; either way, changing this
    /// list is a deliberate compatibility decision, not a side effect.
    const SAVED_FIELDS: &[&str] = &[
        "black_point",
        "blacks",
        "camera_exposure",
        "contrast",
        "crop",
        "curve",
        "effects",
        "exposure",
        "flip_x",
        "flip_y",
        "grading",
        "highlights",
        "hsl",
        "lens_builtin",
        "lens_ca",
        "lens_distortion",
        "lens_profile",
        "lens_vignetting",
        "midtone",
        "noise_chroma",
        "noise_luma",
        "preset_name",
        "preset_settings",
        "profile",
        "rotation",
        "saturation",
        "shadows",
        "sharpening",
        "sharpening_detail",
        "sharpening_masking",
        "sharpening_radius",
        "straighten",
        "temperature",
        "tint",
        "transform",
        "vibrance",
        "wb",
        "white_point",
        "whites",
    ];
    /// Spots and masks never enter the saved recipe, which writes exactly the known
    /// fields; and fields from newer releases survive a round trip.
    #[test]
    fn saved_recipes_write_only_the_known_fields() {
        use crate::model::recipe::Recipe;
        let mut r = Recipe::default();
        r.retouch.push(crate::model::retouch::RetouchOp {
            mode: crate::model::retouch::RetouchMode::Heal,
            shape: crate::model::retouch::RetouchShape::Spot {
                center: [0.5, 0.5],
                radius: 0.01,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.05, 0.],
            patch: None,
        });
        let (saved, local) = r.split_local();
        // The envelope (a preset, a legacy sidecar) writes them all, `preset_settings`
        // included, which releases before its removal require.
        let mut envelope = Vec::new();
        super::serialize_envelope_recipe(&saved, &mut serde_json::Serializer::new(&mut envelope))
            .unwrap();
        let enveloped: serde_json::Value = serde_json::from_slice(&envelope).unwrap();
        let mut written: Vec<&str> = enveloped
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        written.sort();
        assert_eq!(
            written, SAVED_FIELDS,
            "a saved recipe's fields changed; see SAVED_FIELDS before updating it"
        );
        assert_eq!(enveloped["preset_settings"], serde_json::json!({}));
        // The recipe itself no longer holds the copy.
        let json = serde_json::to_value(&saved).unwrap();
        let mut without: Vec<&str> = SAVED_FIELDS.to_vec();
        without.retain(|f| *f != "preset_settings");
        assert_eq!(
            json.as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            without
        );
        let mut v =
            serde_json::json!({"schema": super::SCHEMA, "pipeline": super::SCHEMA, "recipe": json});
        super::migrate_recipe(&mut v).unwrap();
        let back: Recipe = serde_json::from_value(v["recipe"].clone()).unwrap();
        assert_eq!(back.with_local(local), r);
        // A setting from a newer release is kept.
        let newer: Recipe =
            serde_json::from_value(serde_json::json!({"exposure": 0.5, "future_slider": [1, 2]}))
                .unwrap();
        assert_eq!(newer.exposure, 0.5);
        let again = serde_json::to_value(&newer).unwrap();
        assert_eq!(again["future_slider"], serde_json::json!([1, 2]));
    }

    /// AI Denoise needs schema 13 whenever it is not the default, switched off with a
    /// moved Amount too; a recipe without it keeps the version it had.
    #[test]
    fn ai_denoise_is_saved_as_its_own_schema_only_when_set() {
        use super::super::{ai_denoise::AiDenoise, recipe::Recipe};
        let mut r = Recipe::default();
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        assert!(
            serde_json::to_value(&r)
                .unwrap()
                .get("ai_denoise")
                .is_none()
        );
        for setting in [
            AiDenoise {
                enabled: true,
                amount: 0.5,
            },
            AiDenoise {
                enabled: false,
                amount: 0.7,
            },
        ] {
            r.ai_denoise = setting;
            assert_eq!(super::schema_for(&r), super::AI_DENOISE_SCHEMA);
            let saved = serde_json::to_value(&r).unwrap();
            let read: Recipe = serde_json::from_value(saved).unwrap();
            assert_eq!(read.ai_denoise, setting);
            assert!(read.unknown.is_empty());
        }
        // A release that knows nothing of it reads up to 12 only.
        const { assert!(super::AI_DENOISE_SCHEMA > super::LENSFUN_SCHEMA) };
    }

    /// AI Upscale needs schema 22 only when enabled; a recipe with AI Upscale off
    /// keeps its existing version and omits the field.
    #[test]
    fn ai_upscale_is_saved_as_its_own_schema_only_when_set() {
        use super::super::{ai_upscale::AiUpscale, recipe::Recipe};
        let mut r = Recipe::default();
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        assert!(
            serde_json::to_value(&r)
                .unwrap()
                .get("ai_upscale")
                .is_none()
        );
        r.ai_upscale = AiUpscale { enabled: true };
        assert_eq!(super::schema_for(&r), super::AI_UPSCALE_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": &r,
        });
        assert!(!super::reads(&saved, super::LOCAL_CURVES_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(read.ai_upscale, AiUpscale { enabled: true });
        assert!(read.unknown.is_empty());
        assert!(read.validate().is_ok());
        const { assert!(super::AI_UPSCALE_SCHEMA > super::LOCAL_CURVES_SCHEMA) };
    }

    /// An Entire Image mask needs schema 25, over every other setting's, and a
    /// release that reads up to 24 refuses it; without one the version stays.
    #[test]
    fn an_entire_image_mask_is_saved_as_its_own_schema() {
        use super::super::{
            masks::{BITMAP_SAMPLING, BitmapMask, MaskComponent, MaskGroup, MaskShape},
            recipe::Recipe,
        };
        let mut r = Recipe::default();
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::DepthRange {
                low: 0.1,
                high: 0.6,
                falloff: [0.05, 0.15],
                depth: BitmapMask {
                    id: "deadbeef".repeat(4),
                    width: 64,
                    height: 64,
                    sampling: BITMAP_SAMPLING,
                    source: None,
                },
            })],
            ..Default::default()
        });
        assert_eq!(super::schema_for(&r), super::DEPTH_RANGE_SCHEMA);
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::EntireImage)],
            ..Default::default()
        });
        assert_eq!(super::schema_for(&r), super::ENTIRE_IMAGE_SCHEMA);
        let text = super::to_text(&r);
        let saved = serde_json::from_str(&text).unwrap();
        assert!(!super::reads(&saved, super::DEPTH_RANGE_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read = super::from_text(&text).unwrap();
        assert_eq!(read.masks, r.masks);
        assert!(read.validate().is_ok());
    }

    /// HDR on needs schema 14, over AI Denoise's 13, and a release that reads up to 13
    /// refuses it. Values kept while HDR is off keep the version the recipe had: such a
    /// release keeps them as unknown settings, and they come back unchanged.
    #[test]
    fn active_hdr_is_saved_as_its_own_schema_and_kept_values_are_not() {
        use super::super::{hdr::HdrSettings, recipe::Recipe};
        let mut r = Recipe::default();
        assert!(serde_json::to_value(&r).unwrap().get("hdr").is_none());
        r.hdr = HdrSettings {
            limit: 3.,
            ..Default::default()
        };
        r.hdr.sdr.brightness = 0.3;
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        r.ai_denoise.enabled = true;
        assert_eq!(super::schema_for(&r), super::AI_DENOISE_SCHEMA);
        let envelope = |r: &Recipe| {
            serde_json::json!({
                "schema": super::schema_for(r),
                "pipeline": super::schema_for(r),
                "recipe": serde_json::to_value(r).unwrap(),
            })
        };
        // An earlier release reads it, keeping `hdr` as an unknown setting.
        let kept = envelope(&r);
        assert!(super::reads(&kept, super::AI_DENOISE_SCHEMA));
        assert!(kept["recipe"]["hdr"].is_object());
        let read: Recipe = serde_json::from_value(kept["recipe"].clone()).unwrap();
        assert_eq!(read.hdr, r.hdr);
        assert!(read.validate().is_ok());

        r.hdr.enabled = true;
        assert_eq!(super::schema_for(&r), super::HDR_SCHEMA);
        let active = envelope(&r);
        assert!(!super::reads(&active, super::AI_DENOISE_SCHEMA));
        assert!(super::reads(&active, super::NEWEST));
        let read: Recipe = serde_json::from_value(active["recipe"].clone()).unwrap();
        assert_eq!(read.hdr, r.hdr);
        assert!(read.unknown.is_empty());
        // This release reads and renders it.
        assert!(read.validate().is_ok());
        const { assert!(super::HDR_SCHEMA > super::AI_DENOISE_SCHEMA) };
    }

    /// An AI Remove spot needs schema 15, over HDR's 14, and a release that reads
    /// up to 14 refuses it rather than drop the spot when it saves.
    #[test]
    fn a_generated_spot_is_saved_as_its_own_schema() {
        use super::super::recipe::Recipe;
        use super::super::retouch::{RetouchMode, RetouchOp, RetouchPatch, RetouchShape};
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        r.retouch.push(RetouchOp {
            mode: RetouchMode::Heal,
            shape: RetouchShape::Spot {
                center: [0.5, 0.5],
                radius: 0.01,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.05, 0.],
            patch: None,
        });
        assert_eq!(super::schema_for(&r), super::HDR_SCHEMA);
        r.retouch.push(RetouchOp {
            mode: RetouchMode::Generate,
            offset: [0.; 2],
            patch: Some(RetouchPatch {
                id: format!("sha256:{}", "b".repeat(64)),
                width: 8,
                height: 8,
                rect: [0.4, 0.4, 0.6, 0.6],
                generator: "dev.pch.ai-remove/remove".into(),
                model: "m".into(),
                ai_denoise: false,
                summary: None,
            }),
            ..r.retouch[0].clone()
        });
        assert_eq!(super::schema_for(&r), super::GENERATED_SPOTS_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::HDR_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(read.retouch, r.retouch);
        assert!(r.mask_asset_ids().any(|id| id.ends_with(&"b".repeat(64))));
        const { assert!(super::GENERATED_SPOTS_SCHEMA > super::HDR_SCHEMA) };
    }
    /// A Color Range area sample needs schema 16, over AI Remove's 15, and a
    /// release that reads only up to 15 refuses it; a click's sample keeps the
    /// recipe at the version it had.
    #[test]
    fn an_area_sample_is_saved_as_its_own_schema() {
        use crate::model::masks::{ColorSample, MaskComponent, MaskGroup, MaskShape};
        use crate::model::recipe::Recipe;
        let mut r = Recipe::default();
        let range = |samples| MaskGroup {
            components: vec![MaskComponent::new(MaskShape::ColorRange {
                samples,
                amount: 0.5,
            })],
            ..Default::default()
        };
        r.masks
            .push(range(vec![ColorSample::point([0.5, 0.1, 0.])]));
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        r.masks.push(range(vec![ColorSample::Area(vec![
            [0.5, 0.1, 0.],
            [0.4, 0.1, 0.],
        ])]));
        assert_eq!(super::schema_for(&r), super::AREA_SAMPLES_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::GENERATED_SPOTS_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(read.masks, r.masks);
        // A release before area samples reads a sample as `[f32; 3]` and fails.
        let area = &saved["recipe"]["masks"][1]["components"][0]["shape"]["ColorRange"]["samples"];
        assert!(serde_json::from_value::<Vec<[f32; 3]>>(area.clone()).is_err());
        const { assert!(super::AREA_SAMPLES_SCHEMA > super::GENERATED_SPOTS_SCHEMA) };
    }

    #[test]
    fn a_mid_stack_mask_invert_is_saved_as_its_own_schema() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
        use crate::model::recipe::Recipe;
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })
        };
        let mut r = Recipe::default();
        let mut g = MaskGroup {
            components: vec![
                line(),
                MaskComponent {
                    op: MaskOp::Subtract,
                    ..line()
                },
            ],
            invert: true,
            ..Default::default()
        };
        r.masks.push(g.clone());
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        g.add_component(line()).unwrap();
        r.masks[0] = g;
        assert_eq!(super::schema_for(&r), super::MASK_INVERT_AFTER_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::AREA_SAMPLES_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(read.masks, r.masks);
        const { assert!(super::MASK_INVERT_AFTER_SCHEMA > super::AREA_SAMPLES_SCHEMA) };
    }

    #[test]
    fn film_dust_is_saved_as_its_own_schema() {
        use crate::model::film_dust::{FilmDust, FilmDustAsset};
        use crate::model::recipe::Recipe;
        let mut r = Recipe::default();
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        r.film_dust = FilmDust {
            enabled: true,
            sensitivity: 60.,
            asset: Some(FilmDustAsset {
                id: format!("sha256:{}", "c".repeat(64)),
                width: 640,
                height: 480,
                manifest_sha256: "d".repeat(64),
                within_contract: true,
                unknown: Default::default(),
            }),
            excluded: vec![[0.25, 0.75]],
            unknown: Default::default(),
        };
        assert_eq!(super::schema_for(&r), super::FILM_DUST_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::MASK_INVERT_AFTER_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let read: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(read.film_dust, r.film_dust);
        const { assert!(super::FILM_DUST_SCHEMA > super::MASK_INVERT_AFTER_SCHEMA) };
    }

    #[test]
    fn extension_filters_and_panel_off_are_saved_as_schema_19() {
        use crate::model::filters::{FilterInstance, FilterStage};
        use crate::model::masks::MaskGroup;
        use crate::model::panels::{Panel, PanelState};
        use crate::model::recipe::Recipe;

        let sample = || FilterInstance {
            instance_id: "f-1".into(),
            extension_id: "dev.jane.optics".into(),
            filter_id: "film-grain".into(),
            enabled: true,
            stage: FilterStage::Finish,
            params_version: 1,
            seed: 9,
            params: Default::default(),
        };

        // Default recipe stays schema 11 and omits "filters".
        let base = Recipe::default();
        assert_eq!(super::schema_for(&base), super::SCHEMA);
        assert!(
            serde_json::to_value(&base)
                .unwrap()
                .get("filters")
                .is_none()
        );

        // Global filter -> schema 19, refused by schema-18 readers.
        let mut r = Recipe::default();
        r.filters.push(sample());
        assert_eq!(super::schema_for(&r), super::EXTENSION_FILTERS_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::FILM_DUST_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let back: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(back.filters, r.filters);

        // Masked filter -> schema 19.
        let mut r_mask = Recipe::default();
        r_mask.masks.push(MaskGroup {
            filters: vec![sample()],
            ..Default::default()
        });
        assert_eq!(super::schema_for(&r_mask), super::EXTENSION_FILTERS_SCHEMA);

        // Panel::ExtensionFilters == Off -> schema 19, reset to On on removing last global filter.
        let mut r_panel = Recipe::default();
        r_panel.filters.push(sample());
        r_panel.panels.set(Panel::ExtensionFilters, PanelState::Off);
        assert_eq!(super::schema_for(&r_panel), super::EXTENSION_FILTERS_SCHEMA);
        r_panel.remove_global_filter(0);
        assert_eq!(
            r_panel.panels.state(Panel::ExtensionFilters),
            PanelState::On
        );
        assert_eq!(super::schema_for(&r_panel), super::SCHEMA);

        const { assert!(super::EXTENSION_FILTERS_SCHEMA > super::FILM_DUST_SCHEMA) };
    }

    #[test]
    fn mask_color_grading_is_saved_as_schema_20() {
        use crate::model::color_grading::ColorGrading;
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        use crate::model::recipe::Recipe;

        let make_mask = |grading: ColorGrading| MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })],
            adjust: LocalAdjust {
                grading,
                ..Default::default()
            },
            ..Default::default()
        };

        // Default mask grading stays at schema 11 and omits "grading".
        let mut r = Recipe::default();
        r.masks.push(make_mask(ColorGrading::default()));
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        let default_json = serde_json::to_value(&r).unwrap();
        assert!(default_json["masks"][0]["adjust"].get("grading").is_none());

        // Active grading and non-default dormant values (blending, balance, hue)
        // both serialize "grading" and require schema 20.
        for grading in [
            ColorGrading {
                shadows: [210. / 360., 0.4, 0.],
                ..Default::default()
            },
            ColorGrading {
                blending: 0.75,
                ..Default::default()
            },
            ColorGrading {
                balance: -0.2,
                ..Default::default()
            },
            ColorGrading {
                midtones: [0.25, 0., 0.],
                ..Default::default()
            },
        ] {
            r.masks[0].adjust.grading = grading;
            assert_eq!(super::schema_for(&r), super::MASK_COLOR_GRADING_SCHEMA);
            let saved = serde_json::json!({
                "schema": super::schema_for(&r),
                "pipeline": super::schema_for(&r),
                "recipe": &r,
            });
            assert!(!super::reads(&saved, super::EXTENSION_FILTERS_SCHEMA));
            assert!(super::reads(&saved, super::NEWEST));
            let back: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
            assert_eq!(back.masks, r.masks);
        }

        const { assert!(super::MASK_COLOR_GRADING_SCHEMA > super::EXTENSION_FILTERS_SCHEMA) };
    }

    #[test]
    fn a_mask_light_is_saved_as_schema_26() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape, MaskWhiteBalance};
        use crate::model::recipe::Recipe;

        let mut r = Recipe::default();
        r.masks.push(MaskGroup::default());
        assert_eq!(super::schema_for(&r), super::SCHEMA);
        // Newer than any other setting's, so it wins over them.
        r.masks[0]
            .components
            .push(MaskComponent::new(MaskShape::EntireImage));
        assert_eq!(super::schema_for(&r), super::ENTIRE_IMAGE_SCHEMA);
        r.masks[0].adjust.white_balance = Some(MaskWhiteBalance {
            temperature: 3200.,
            tint: 8.,
        });
        assert_eq!(super::schema_for(&r), super::MASK_WHITE_BALANCE_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": &r,
        });
        assert!(!super::reads(&saved, super::ENTIRE_IMAGE_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let back: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(back.masks, r.masks);
    }

    #[test]
    fn mask_point_color_and_grain_are_saved_as_schema_27() {
        use crate::model::masks::{MaskGroup, MaskWhiteBalance};
        use crate::model::point_color::PointColor;
        use crate::model::recipe::Recipe;

        let mut plain = Recipe::default();
        plain.masks.push(MaskGroup::default());
        // Newer than any other setting's, so they win over it.
        plain.masks[0].adjust.white_balance = Some(MaskWhiteBalance {
            temperature: 3200.,
            tint: 8.,
        });
        assert_eq!(super::schema_for(&plain), super::MASK_WHITE_BALANCE_SCHEMA);
        let mut swatch = plain.clone();
        swatch.masks[0].point_colors = vec![PointColor::sampled([1.5, 0.6, 0.3])];
        let mut grain = plain.clone();
        grain.masks[0].adjust.grain = -0.4;
        for r in [swatch, grain] {
            assert_eq!(super::schema_for(&r), super::MASK_POINT_COLOR_GRAIN_SCHEMA);
            let saved = serde_json::json!({
                "schema": super::schema_for(&r),
                "pipeline": super::schema_for(&r),
                "recipe": &r,
            });
            assert!(!super::reads(&saved, super::MASK_WHITE_BALANCE_SCHEMA));
            assert!(super::reads(&saved, super::NEWEST));
            let back: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
            assert_eq!(back.masks, r.masks);
        }
    }

    #[test]
    fn local_curves_are_saved_as_schema_21() {
        use crate::model::masks::{LocalCurves, MaskGroup};
        use crate::model::recipe::Recipe;

        let mut r = Recipe::default();
        r.masks.push(MaskGroup::default());
        assert_eq!(super::schema_for(&r), super::SCHEMA);

        // Non-default refine_saturation alone requires schema 21 because `curves` is serialized.
        r.masks[0].curves.refine_saturation = 0.5;
        assert_eq!(super::schema_for(&r), super::LOCAL_CURVES_SCHEMA);
        let saved = serde_json::json!({
            "schema": super::schema_for(&r),
            "pipeline": super::schema_for(&r),
            "recipe": r,
        });
        assert!(!super::reads(&saved, super::MASK_COLOR_GRADING_SCHEMA));
        assert!(super::reads(&saved, super::NEWEST));
        let back: Recipe = serde_json::from_value(saved["recipe"].clone()).unwrap();
        assert_eq!(back.masks, r.masks);

        // Resetting back to default drops back to schema 11.
        r.masks[0].curves = LocalCurves::default();
        assert_eq!(super::schema_for(&r), super::SCHEMA);

        // Non-identity channel curve requires schema 21.
        r.masks[0].curves.channels[2].points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
        assert_eq!(super::schema_for(&r), super::LOCAL_CURVES_SCHEMA);

        const { assert!(super::LOCAL_CURVES_SCHEMA > super::MASK_COLOR_GRADING_SCHEMA) };
    }
}
