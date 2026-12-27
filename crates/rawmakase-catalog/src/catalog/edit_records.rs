//! Reading the edits that `crate::edits` resolves: one photo's, or many photos'
//! in one transaction, alone or with what an export reads of the people in them.
use super::db::{Reads, sql};
use super::value::row;
use super::{Catalog, KeywordNode, NamedFaces, PhotoId};
use crate::edits::{EditRecord, PhotoRecord};
use crate::ids::PhotoUuid;
use anyhow::Result;
use std::collections::BTreeSet;

/// What an export does with the people in its photos.
#[derive(Clone, Copy, Debug)]
pub enum PeopleInExport<'a> {
    /// Remove Person Info: their keywords are left out, so people's keywords are read
    /// with the keyword tree, for the keywords under a person's.
    LeftOut,
    /// Their named faces are written as face regions: the faces this model found.
    AsRegions(&'a str),
}

/// What an export reads of its photos ([`Catalog::export_read`]).
#[derive(Debug)]
pub struct ExportRead {
    /// Each photo's record, in order.
    pub records: Vec<PhotoRecord>,
    /// Each photo's UUID, in order.
    pub uuids: Vec<Option<PhotoUuid>>,
    /// With [`PeopleInExport::LeftOut`], people's keywords ([`Catalog::person_keywords`])
    /// and every keyword; otherwise empty.
    pub person_keywords: BTreeSet<i64>,
    /// Every keyword, with its parent, alongside `person_keywords`.
    pub keyword_tree: Vec<KeywordNode>,
    /// With [`PeopleInExport::LeftOut`], each photo's keywords but people's, in order, as
    /// the Keywords token names them (`NameFields::keywords_without_people`);
    /// otherwise empty.
    pub keywords_without_people: Vec<String>,
    /// With [`PeopleInExport::AsRegions`], each photo's named faces, in order
    /// ([`Catalog::named_faces`]); otherwise empty.
    pub named_faces: Vec<NamedFaces>,
}

impl Catalog {
    /// Photo `id`'s edit as stored.
    pub fn edit_record(&self, id: PhotoId) -> Result<EditRecord> {
        edit_record(&self.db, id, &self.assets)
    }
    /// The records of `ids`, in order, read in one transaction: one consistent
    /// state of the catalog however many photos there are.
    pub fn photo_records(&self, ids: &[PhotoId]) -> Result<Vec<PhotoRecord>> {
        self.db.snapshot(|s| records(s, ids, &self.assets))
    }
    /// What an export of `ids` reads, in one transaction: their records and UUIDs and,
    /// as `people` asks, people's keywords or their named faces. A change between
    /// separate reads (Synchronize Folder on another connection) could otherwise pair
    /// one state's keywords with another's people.
    pub fn export_read(&self, ids: &[PhotoId], people: PeopleInExport<'_>) -> Result<ExportRead> {
        self.db.snapshot(|s| {
            let mut read = ExportRead {
                records: records(s, ids, &self.assets)?,
                uuids: super::photo_uuids::uuids(s, ids)?,
                person_keywords: BTreeSet::new(),
                keyword_tree: Vec::new(),
                keywords_without_people: Vec::new(),
                named_faces: Vec::new(),
            };
            match people {
                PeopleInExport::LeftOut => {
                    read.person_keywords = super::people::person_keywords(s)?;
                    read.keyword_tree = super::rule_inputs::keyword_tree(s)?;
                    read.keywords_without_people = ids
                        .iter()
                        .map(|id| Ok(super::naming::keyword_names(s, *id)?.1))
                        .collect::<Result<_>>()?;
                }
                PeopleInExport::AsRegions(model) => {
                    read.named_faces = ids
                        .iter()
                        .map(|id| super::people::named_faces(s, *id, model))
                        .collect::<Result<_>>()?;
                }
            }
            Ok(read)
        })
    }
}

/// [`Catalog::photo_records`], read through `db`.
fn records(
    db: &impl Reads,
    ids: &[PhotoId],
    assets: &crate::storage::recipe_assets::SharedSource,
) -> Result<Vec<PhotoRecord>> {
    row! {
        struct Rated {
            rating: i32,
            label: String,
            captured: String,
        }
    }
    ids.iter()
        .map(|&id| {
            let rated: Rated = db.read_one(
                sql!("SELECT rating,label,captured FROM photos WHERE id=?"),
                &[&id],
            )?;
            Ok(PhotoRecord {
                edit: edit_record(db, id, assets)?,
                descriptive: super::descriptive::read(db, id)?,
                keywords: super::descriptive::keywords(db, id)?,
                rating: rated.rating,
                label: rated.label,
                captured: rated.captured,
            })
        })
        .collect()
}

/// Photo `id`'s edit as stored, resolving its references through `assets`.
pub(super) fn edit_record(
    db: &impl Reads,
    id: PhotoId,
    assets: &crate::storage::recipe_assets::SharedSource,
) -> Result<EditRecord> {
    row! {
        struct Columns {
            recipe: Option<String>,
            export: Option<String>,
            identity: Option<String>,
            lightroom: Option<String>,
            orientation: Option<String>,
        }
    }
    let columns: Columns = db.read_one(
        sql!("SELECT recipe,export_options,identity,lightroom_develop,orientation FROM photos WHERE id=?"),
        &[&id],
    )?;
    Ok(EditRecord {
        recipe: columns.recipe,
        export: columns.export,
        identity: columns.identity,
        local: super::edits::local_text(db, id)?,
        lightroom: columns.lightroom,
        orientation: columns
            .orientation
            .as_deref()
            .and_then(crate::lr_develop::orientation),
        assets: assets.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::edits::{Origin, resolve};
    use crate::{
        export_settings::ExportOptions, model::recipe::Recipe, raw_defaults::DevelopDefaults,
    };
    use std::path::Path;

    /// Each photo's catalog id and file.
    type Photos = Vec<(PhotoId, std::path::PathBuf)>;
    /// A catalog of three copies of the synthetic chart DNG.
    fn catalog() -> Result<(tempfile::TempDir, Catalog, Photos)> {
        let d = tempfile::tempdir()?;
        let photos = d.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng");
        for name in ["a.dng", "b.dng", "c.dng"] {
            std::fs::copy(&chart, photos.join(name))?;
        }
        let mut c = Catalog::create(&d.path().join("resolve.rawmakase"))?;
        c.add_folder(&photos)?;
        let photos = c.photos()?.into_iter().map(|p| (p.id, p.path)).collect();
        Ok((d, c, photos))
    }
    /// The chart's metadata as the decoder reports it, enough to resolve its edits;
    /// the catalog crate does not decode photos.
    fn chart_metadata() -> crate::camera_data::Metadata {
        crate::camera_data::Metadata {
            make: "RAWmakase".into(),
            model: "Synthetic D65".into(),
            width: 64,
            height: 64,
            wb: [2., 1., 1.5],
            daylight_wb: [2., 1., 1.5],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        }
    }
    fn set_lightroom(c: &Catalog, id: PhotoId, text: &str) -> Result<()> {
        c.db_for_tests().execute(
            "UPDATE photos SET lightroom_develop=? WHERE id=?",
            rusqlite::params![text, id.0],
        )?;
        Ok(())
    }

    #[test]
    fn empty_lightroom_text_is_no_edit() -> Result<()> {
        let (_d, c, photos) = catalog()?;
        let id = photos[0].0;
        assert!(!c.has_edit(id)?);
        set_lightroom(&c, id, "")?;
        assert!(!c.has_edit(id)?);
        set_lightroom(&c, id, "s = { Exposure2012 = 0.5 }")?;
        assert!(c.has_edit(id)?);
        Ok(())
    }

    #[test]
    fn lightroom_orientation_survives_with_and_without_develop_settings() -> Result<()> {
        let (_d, mut c, photos) = catalog()?;
        let (edited, plain, matching) = (&photos[0], &photos[1], &photos[2]);
        set_lightroom(&c, edited.0, "s = { Exposure2012 = 0.25 }")?;
        c.db_for_tests().execute(
            "UPDATE photos SET orientation=CASE WHEN id=? THEN 'AB' ELSE 'CD' END",
            [matching.0.0],
        )?;
        let m = chart_metadata();
        let defaults = std::sync::Arc::new(crate::raw_defaults::brighter_defaults());
        let ids = [edited.0, plain.0, matching.0];
        assert_eq!(c.edited(&ids)?, [true, false, false]);
        let target = crate::lr_develop::orientation("CD");
        assert_eq!(c.preview_states(&ids)?[0], (true, target));
        assert_eq!(c.preview_states(&ids)?[1], (false, target));
        assert!(!c.has_edit(plain.0)?);
        assert!(c.lightroom_develop(plain.0)?.is_none());
        for (i, record) in c.photo_records(&ids)?.iter().enumerate() {
            let (id, path) = &photos[i];
            let edit = resolve(&record.edit, path, &m, &[], &defaults)?;
            let start = crate::edits::Start::capture(&c.edit_record(*id)?, path, defaults.clone())?;
            assert_eq!(start.resolve(&m, &[])?.recipe, edit.recipe);
            assert_eq!(edit.recipe.rotation, [2, 2, 0][i]);
            assert!(!edit.recipe.flip_x && !edit.recipe.flip_y);
            assert_eq!(edit.recipe.exposure, [0.25, 0.7, 0.7][i]);
            if i == 2 {
                assert_eq!(edit.recipe, defaults.resolve(&m, &[]).recipe);
            }
        }
        let saved = Recipe {
            rotation: 1,
            flip_x: true,
            ..Recipe::for_metadata(&m)
        };
        c.save_edit(
            edited.0,
            &edited.1,
            &crate::storage::Identity::read(&edited.1)?,
            &saved,
            &ExportOptions::default(),
            super::super::HistoryUpdate::Keep,
        )?;
        assert_eq!(c.preview_states(&ids)?[0], (true, None));
        let edit = resolve(&c.edit_record(edited.0)?, &edited.1, &m, &[], &defaults)?;
        assert_eq!(edit.origin, Origin::Saved);
        assert_eq!(edit.recipe, saved);
        Ok(())
    }

    #[test]
    fn a_saved_edit_comes_first_then_lightroom_then_the_defaults() -> Result<()> {
        let (_d, mut c, photos) = catalog()?;
        let metadata = chart_metadata();
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let defaults = crate::raw_defaults::brighter_defaults();
        let resolve_photo = |c: &Catalog, (id, path): &(PhotoId, std::path::PathBuf)| {
            resolve(&c.edit_record(*id)?, path, &metadata, &profiles, &defaults)
        };
        // Saved, masks included: they are stored apart from the recipe.
        let mut saved = Recipe::with_profiles(&metadata, &profiles);
        saved.exposure = 0.4;
        saved.masks.push(crate::model::masks::MaskGroup {
            components: vec![crate::model::masks::MaskComponent::new(
                crate::model::masks::MaskShape::Radial {
                    center: [0.5, 0.5],
                    radii: [0.2, 0.1],
                    angle: 0.,
                    feather: 0.5,
                },
            )],
            adjust: crate::model::masks::LocalAdjust {
                shadows: 0.5,
                ..Default::default()
            },
            ..Default::default()
        });
        let export = ExportOptions {
            quality: 80,
            max_edge: 0,
            ..Default::default()
        };
        let (a, b, unedited) = (&photos[0], &photos[1], &photos[2]);
        c.save_edit(
            a.0,
            &a.1,
            &crate::storage::Identity::read(&a.1)?,
            &saved,
            &export,
            super::super::HistoryUpdate::Keep,
        )?;
        // A Lightroom edit under it changes nothing.
        set_lightroom(&c, a.0, "s = { Exposure2012 = 0.25 }")?;
        let resolved = resolve_photo(&c, a)?;
        assert_eq!(resolved.origin, Origin::Saved);
        assert_eq!(resolved.recipe, saved);
        assert_eq!(resolved.export.quality, 80);
        assert_eq!(resolved.recipe, c.load_edit(a.0, &a.1)?.unwrap().recipe);

        let text = "s = { Exposure2012 = 0.25 }";
        set_lightroom(&c, b.0, text)?;
        let resolved = resolve_photo(&c, b)?;
        assert_eq!(resolved.origin, Origin::Lightroom);
        // From Adobe Default, as Lightroom stores it, whatever the raw defaults.
        assert_eq!(
            resolved.recipe,
            crate::lr_develop::convert_develop(text, &metadata, &profiles, None)?.0
        );
        assert_eq!(resolved.recipe.exposure, 0.25);

        let resolved = resolve_photo(&c, unedited)?;
        assert_eq!(resolved.origin, Origin::Defaults);
        assert_eq!(
            resolved.recipe,
            defaults.resolve(&metadata, &profiles).recipe
        );
        assert_eq!(resolved.recipe.exposure, 0.7);
        // Empty Lightroom settings are none.
        set_lightroom(&c, unedited.0, "")?;
        assert_eq!(resolve_photo(&c, unedited)?.origin, Origin::Defaults);
        Ok(())
    }

    /// A source chosen once ([`crate::edits::Start`]) and resolved later gives what
    /// [`resolve`] gives; the sources only previews and Develop use keep their own
    /// rules.
    #[test]
    fn a_captured_start_resolves_as_resolve_does() -> Result<()> {
        use crate::edits::Start;
        use std::sync::Arc;
        let (_d, mut c, photos) = catalog()?;
        let metadata = chart_metadata();
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let defaults = Arc::new(crate::raw_defaults::brighter_defaults());
        let (a, b, unedited) = (&photos[0], &photos[1], &photos[2]);
        let mut saved = Recipe::with_profiles(&metadata, &profiles);
        saved.exposure = 0.4;
        c.save_edit(
            a.0,
            &a.1,
            &crate::storage::Identity::read(&a.1)?,
            &saved,
            &ExportOptions::default(),
            super::super::HistoryUpdate::Keep,
        )?;
        set_lightroom(&c, b.0, "s = { Exposure2012 = 0.25 }")?;
        set_lightroom(&c, unedited.0, "")?;
        for (photo, origin) in [
            (a, Origin::Saved),
            (b, Origin::Lightroom),
            (unedited, Origin::Defaults),
        ] {
            let record = c.edit_record(photo.0)?;
            let start = Start::capture(&record, &photo.1, defaults.clone())?;
            let later = start.resolve(&metadata, &profiles)?;
            let now = resolve(&record, &photo.1, &metadata, &profiles, &defaults)?;
            assert_eq!(
                (
                    later.origin,
                    &later.recipe,
                    later.export.quality,
                    &later.warnings
                ),
                (origin, &now.recipe, now.export.quality, &now.warnings)
            );
        }
        // An unreadable Lightroom edit is an error either way; only `resolve` says
        // whose it is.
        set_lightroom(&c, b.0, "not Lightroom")?;
        let record = c.edit_record(b.0)?;
        let later = Start::capture(&record, &b.1, defaults.clone())?
            .resolve(&metadata, &profiles)
            .unwrap_err();
        let now = resolve(&record, &b.1, &metadata, &profiles, &defaults).unwrap_err();
        assert!(!format!("{later:#}").contains("Its Lightroom edit can't be read"));
        assert!(format!("{now:#}").starts_with("Its Lightroom edit can't be read"));
        // A preview's recipe is read as it is, not validated, and Adobe Default
        // ignores the defaults.
        let mut out_of_bounds = saved.clone();
        out_of_bounds.exposure = 99.;
        assert!(out_of_bounds.validate().is_err());
        assert_eq!(
            Start::Recipe(std::sync::Arc::new(out_of_bounds.clone()))
                .resolve(&metadata, &profiles)?
                .recipe,
            out_of_bounds
        );
        let adobe = Start::AdobeDefault.resolve(&metadata, &profiles)?;
        assert_eq!(
            (adobe.origin, adobe.recipe),
            (
                Origin::Defaults,
                Recipe::with_profiles(&metadata, &profiles)
            )
        );
        Ok(())
    }

    /// Issue #870: a file whose modification time alone changed, as a cloud
    /// mount or `touch` can leave it, keeps its edit and takes saves; one whose
    /// bytes changed stays protected.
    #[test]
    fn a_new_modification_time_alone_keeps_the_edit_and_its_saves() -> Result<()> {
        use crate::storage::Identity;
        let (_d, mut c, photos) = catalog()?;
        let (id, path) = &photos[0];
        let opened = Identity::read(path)?;
        let mut edit = Recipe {
            exposure: 0.1,
            ..Default::default()
        };
        let save = |c: &mut Catalog, source: &Identity, edit: &Recipe| {
            c.save_edit(
                *id,
                path,
                source,
                edit,
                &ExportOptions::default(),
                super::super::HistoryUpdate::Keep,
            )
        };
        save(&mut c, &opened, &edit)?;

        let file = std::fs::File::options().write(true).open(path)?;
        let modified = file.metadata()?.modified()?;
        file.set_modified(modified + std::time::Duration::from_secs(2))?;
        drop(file);
        let touched = Identity::read(path)?;
        assert_ne!(touched, opened);
        assert_eq!(c.load_edit(*id, path)?.unwrap().recipe, edit);
        // The editor still holds the identity read when the photo was opened.
        edit.exposure = 0.2;
        save(&mut c, &opened, &edit)?;
        assert_eq!(c.load_edit(*id, path)?.unwrap().recipe, edit);
        // The saved edit now names the file as it is.
        let stored: Identity = serde_json::from_str(&c.edit_record(*id)?.identity.expect("saved"))?;
        assert_eq!(stored, touched);

        // Same size, other bytes: another photo, never given this edit.
        let mut bytes = std::fs::read(path)?;
        bytes[16] ^= 0xff;
        std::fs::write(path, bytes)?;
        let error = format!("{:#}", c.load_edit(*id, path).unwrap_err());
        assert!(error.contains("protected"), "{error}");
        assert!(save(&mut c, &opened, &edit).is_err());
        assert!(save(&mut c, &Identity::read(path)?, &edit).is_err());
        Ok(())
    }

    /// Issue #1426: an edit row whose Point Color swatches include ones Camera Raw
    /// would drop (ranges out of order, or a value that was not a number, stored as
    /// `null`) opens without them, keeps everything else, and saves again.
    #[test]
    fn an_edit_row_with_swatches_camera_raw_would_drop_opens_without_them() -> Result<()> {
        use crate::model::point_color::PointColor;
        let (_d, mut c, photos) = catalog()?;
        let (id, path) = &photos[0];
        let identity = crate::storage::Identity::read(path)?;
        let valid = PointColor {
            shift: [0.25, 0., -0.5],
            ..PointColor::sampled([1., 0.5, 0.5])
        };
        let edit = Recipe {
            exposure: 0.5,
            point_colors: vec![valid],
            ..Default::default()
        };
        let save = |c: &mut Catalog, edit: &Recipe| {
            c.save_edit(
                *id,
                path,
                &identity,
                edit,
                &ExportOptions::default(),
                super::super::HistoryUpdate::Keep,
            )
        };
        save(&mut c, &edit)?;

        let text = c.edit_record(*id)?.recipe.expect("saved");
        let mut stored: serde_json::Value = serde_json::from_str(&text)?;
        let swatch = stored["point_colors"][0].clone();
        let mut out_of_order = swatch.clone();
        out_of_order["luminance_range"] = serde_json::json!([0.9, 0.1, 0.2, 0.3]);
        let mut not_a_number = swatch.clone();
        not_a_number["source"][1] = serde_json::Value::Null;
        stored["point_colors"] = serde_json::json!([not_a_number, swatch, out_of_order]);
        c.db_for_tests().execute(
            "UPDATE photos SET recipe=? WHERE id=?",
            rusqlite::params![stored.to_string(), id.0],
        )?;

        let read = c.load_edit(*id, path)?.expect("saved").recipe;
        assert_eq!(read, edit);
        save(&mut c, &read)?;
        assert_eq!(c.load_edit(*id, path)?.expect("saved").recipe, edit);
        Ok(())
    }

    #[test]
    fn an_edit_that_cant_be_used_is_an_error_never_the_defaults() -> Result<()> {
        let (_d, mut c, photos) = catalog()?;
        let metadata = chart_metadata();
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let defaults = DevelopDefaults::default();
        let resolve_photo = |c: &Catalog, (id, path): &(PhotoId, std::path::PathBuf)| {
            c.edit_record(*id)
                .and_then(|record| resolve(&record, path, &metadata, &profiles, &defaults))
                .map(|r| r.origin)
                .map_err(|e| format!("{e:#}"))
        };
        let (changed, unreadable, lightroom) = (&photos[0], &photos[1], &photos[2]);
        let edit = Recipe::with_profiles(&metadata, &profiles);
        c.save_edit(
            changed.0,
            &changed.1,
            &crate::storage::Identity::read(&changed.1)?,
            &edit,
            &ExportOptions::default(),
            super::super::HistoryUpdate::Keep,
        )?;
        // The file it was saved for was replaced: the edit is protected.
        let mut bytes = std::fs::read(&changed.1)?;
        bytes.extend_from_slice(b"changed");
        std::fs::write(&changed.1, bytes)?;
        let error = resolve_photo(&c, changed).unwrap_err();
        assert!(error.contains("protected"), "{error}");

        c.save_edit(
            unreadable.0,
            &unreadable.1,
            &crate::storage::Identity::read(&unreadable.1)?,
            &edit,
            &ExportOptions::default(),
            super::super::HistoryUpdate::Keep,
        )?;
        c.db_for_tests()
            .execute("UPDATE photos SET recipe='{' WHERE id=?", [unreadable.0.0])?;
        assert!(resolve_photo(&c, unreadable).is_err());

        // Settings cut off mid-value.
        set_lightroom(&c, lightroom.0, "s = { Exposure2012 = ")?;
        let error = resolve_photo(&c, lightroom).unwrap_err();
        assert!(error.contains("Lightroom edit can't be read"), "{error}");
        Ok(())
    }
}
