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
