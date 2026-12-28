//! Opening a catalog for a command-line command: `render --catalog` and the
//! binary's catalog commands, which report an upgrade and its backup on standard
//! error rather than in a window. Nothing here reaches `app`
//! (`scripts/deps-closures.txt`).
use anyhow::Result;
use std::io::Write;
use std::path::Path;

/// Opens the catalog at `path` for a command, upgrading one of an earlier format
/// first and removing an archived Lightroom catalog: their progress, and where
/// the upgrade's backup is, go to `err` (the process's standard error). A failed
/// write of the progress is ignored; one of the notices after it is an error, so
/// the command doesn't go on without them.
pub fn open_catalog(path: &Path, err: &mut dyn Write) -> Result<crate::catalog::Catalog> {
    use crate::catalog::OpeningProgress;
    let mut last = None;
    let mut progress = |progress: OpeningProgress| {
        // A line per tenth of the way.
        let step = match progress {
            OpeningProgress::Upgrading { done, total } => Some(done * 10 / total.max(1)),
            OpeningProgress::Compacting => None,
        };
        if last != Some(step) {
            last = Some(step);
            let _ = writeln!(err, "{progress}");
        }
    };
    let mut catalog = crate::catalog_environment::catalogs().open_reporting(path, &mut progress)?;
    let archive = catalog.remove_unused_data(&mut progress);
    if let Some(error) = archive {
        writeln!(
            err,
            "The catalog couldn't be made smaller: {error}. It is tried again the next time \
             the catalog opens."
        )?;
    }
    if let Some(upgraded) = catalog.upgraded() {
        writeln!(
            err,
            "Upgraded the catalog from format {} for this release. A copy of it as it was is at {}.",
            upgraded.from,
            upgraded.backup.display()
        )?;
        if let Some(earlier) = upgraded.earlier_backups_note() {
            writeln!(err, "{earlier}")?;
        }
        if upgraded.unreadable > 0 {
            writeln!(
                err,
                "{} stored edits could not be read and were left as they were.",
                upgraded.unreadable
            )?;
        }
        if let Some(error) = &upgraded.vacuum_error {
            writeln!(
                err,
                "The disk space it no longer needs could not be given back: {error}"
            )?;
        }
    }
    catalog.remove_earlier_backups();
    Ok(catalog)
}

/// The photo of catalog `c` whose file is `input` (a master, not a virtual
/// copy); an error when there is none, or when two of its folders are found at
/// the same place.
pub fn photo_at(c: &crate::catalog::Catalog, input: &Path) -> Result<crate::catalog::PhotoId> {
    let input = input.canonicalize()?;
    let found: Vec<_> = c
        .photos()?
        .into_iter()
        .filter(|p| p.master.is_none() && p.path.canonicalize().is_ok_and(|p| p == input))
        .map(|p| p.id)
        .collect();
    match found[..] {
        [photo] => Ok(photo),
        [] => anyhow::bail!("{} is not in the catalog", input.display()),
        _ => anyhow::bail!(
            "{} is {} photos in the catalog: two of its folders are found at the same place",
            input.display(),
            found.len()
        ),
    }
}

/// The edit photo `photo` of catalog `c` develops with, its spots and masks
/// read with it; masks made from a selection are read from the catalog, as in
/// the app.
pub fn photo_edit(
    c: &crate::catalog::Catalog,
    photo: crate::catalog::PhotoId,
) -> Result<crate::edits::EditRecord> {
    crate::storage::mask_assets::add_loader(c.mask_asset_loader());
    // One consistent read: the recipe with the spots and masks saved with it.
    c.photo_records(&[photo])?
        .pop()
        .map(|record| record.edit)
        .ok_or_else(|| anyhow::anyhow!("The photo is not in the catalog"))
}

/// The stored edit of the photo at `input` in `catalog`: of the master, as a path
/// names it, not of a virtual copy. A photo the catalog doesn't have, or has more
/// than once (two folders found at the same place), is an error. Opening the catalog
/// prepares it as the app does, and its selection masks' rasters are read back from it
/// from then on, for this process. Opening it reports to `err` ([`open_catalog`]).
pub fn catalog_edit(
    catalog: &Path,
    input: &Path,
    err: &mut dyn Write,
) -> Result<crate::edits::EditRecord> {
    let c = open_catalog(catalog, err)?;
    let photo = photo_at(&c, input)?;
    photo_edit(&c, photo)
}

/// Loads the legacy `*.rawmakase.json` sidecar for `input` (beside the photo or
/// in the desktop data folder), if one exists.
pub fn legacy_sidecar(input: &Path) -> Result<Option<crate::model::recipe::Recipe>> {
    Ok(
        crate::catalog::legacy_sidecar::load(input, Some(&crate::environment::data_dir()))?
            .map(|sidecar| sidecar.recipe),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_settings::ExportOptions;
    use crate::model::recipe::Recipe;
    use crate::render_command::{Console, Desktop, Render, render};
    use rawmakase_cancel::Cancel;

    /// Desktop `render` resolves real catalog edits (with `--catalog`) and real
    /// legacy sidecars (without `--catalog`) through `catalog_edit` and
    /// `legacy_sidecar` callbacks.
    #[test]
    fn render_resolves_real_catalog_and_legacy_sidecar_callbacks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
        let photo = photos.join("chart.dng");
        std::fs::copy(&chart, &photo)?;

        let catalog_path = dir.path().join("photos.rawmakase");
        let mut c = crate::catalog::Catalog::create(&catalog_path)?;
        c.add_folder(&photos)?;
        let photo_id = photo_at(&c, &photo)?;
        drop(c);

        // Save a legacy sidecar beside the photo (after catalog creation so
        // `add_folder` didn't import it into the catalog).
        let metadata = crate::photo::open(&photo, &crate::photo::LensProfiles::none())?.metadata;
        let sidecar_recipe = Recipe {
            exposure: 0.35,
            ..Recipe::for_metadata(&metadata)
        };
        crate::catalog::legacy_sidecar::save(
            &photo,
            &sidecar_recipe,
            &ExportOptions::default(),
            &crate::environment::data_dir(),
        )?;

        let preset_path = dir.path().join("DefaultBright.xmp");
        std::fs::write(
            &preset_path,
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+0.70"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">DefaultBright</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        )?;
        let raw_defaults = crate::library::RawDefaults {
            master: crate::library::DefaultChoice::Preset {
                id: preset_path.to_string_lossy().into_owned(),
                name: "DefaultBright".into(),
            },
            ..Default::default()
        };

        let ctx_fn = |_: bool| Ok(crate::library::Context::builder().build()?);
        let run_render = |catalog: Option<&Path>, tag: &str| -> Result<f32> {
            let saved = dir.path().join(format!("{tag}-recipe.json"));
            let mut out = Vec::new();
            let mut err = Vec::new();
            render(
                &Render {
                    input: photo.clone(),
                    output: dir.path().join(format!("{tag}.tif")),
                    save_recipe: Some(saved.clone()),
                    catalog: catalog.map(Path::to_path_buf),
                    max_edge: 64,
                    ..Default::default()
                },
                &Desktop {
                    context: &ctx_fn,
                    libraries: &Default::default(),
                    raw_defaults: &|| raw_defaults.clone(),
                    catalog_edit: Some(&catalog_edit),
                    legacy_sidecar: Some(&legacy_sidecar),
                    filter_resolver: None,
                },
                Cancel::NEVER,
                &mut Console {
                    out: &mut out,
                    err: &mut err,
                },
            )?;
            Ok(crate::presets::load_preset(&saved)?.recipe.exposure)
        };

        // Without `--catalog`, the legacy sidecar wins over raw defaults.
        assert!((run_render(None, "sidecar")? - 0.35).abs() < 1e-4);
        // With `--catalog` when the photo has no saved edit in the catalog,
        // the legacy sidecar is ignored and raw defaults apply.
        assert!((run_render(Some(&catalog_path), "catalog-empty")? - 0.70).abs() < 1e-4);

        // Once an edit is saved in the catalog, `--catalog` uses that edit.
        let mut c = crate::catalog::Catalog::open(&catalog_path)?;
        let catalog_recipe = Recipe {
            exposure: 0.9,
            ..Recipe::for_metadata(&metadata)
        };
        let identity = crate::storage::Identity::read(&photo)?;
        c.save_edit(
            photo_id,
            &photo,
            &identity,
            &catalog_recipe,
            &ExportOptions::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        drop(c);
        assert!((run_render(Some(&catalog_path), "catalog-saved")? - 0.9).abs() < 1e-4);
        Ok(())
    }

    /// The command line deletes the backups earlier upgrades left once the
    /// catalog opens again after an upgrade, keeping the one the upgrade wrote.
    /// The session read again deletes none: the session that upgraded it may be
    /// the one going on.
    #[test]
    fn the_command_line_keeps_only_the_newest_backup_and_a_reread_session_none() -> Result<()> {
        let (f, earlier) = crate::catalog_session::upgrade_tests::with_earlier_backup()?;
        let mut err = Vec::new();
        let upgraded = super::open_catalog(&f.path, &mut err)?
            .upgraded()
            .cloned()
            .unwrap();
        assert!(String::from_utf8(err)?.contains("The older copy beside it"));
        assert!(earlier.exists());
        let location = crate::catalog::CatalogLocation::from(f.path.as_path());
        let reread = crate::catalog_session::CatalogSession::open(&location)?;
        assert!(reread.upgraded.is_none());
        drop(reread);
        assert!(earlier.exists());
        drop(super::open_catalog(&f.path, &mut Vec::new())?);
        assert!(!earlier.exists());
        assert!(upgraded.backup.exists());
        Ok(())
    }
}
