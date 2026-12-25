//! Edits saved beside the RAW (`*.rawmakase.json`) by releases before the
//! catalog: identity-checked, with a fallback store for read-only folders and
//! conflict protection. Adding a folder imports them; RAWmakase no longer
//! writes them; the writer stays for the persistence tests. Not to be confused
//! with [`sidecars`](super::sidecars), the XMP metadata files beside a photo.
use crate::export_settings::ExportOptions;
use crate::model::recipe::{LocalEdits, Recipe};
use crate::model::saved_format::{migrate_recipe, schema_for};
use crate::storage::{Identity, atomic_json, bitmaps};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

/// A photo's saved edit. Unknown fields (from a newer release) are kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sidecar {
    pub schema: u32,
    pub pipeline: u32,
    pub source: Identity,
    /// The recipe with its spots and masks, which are saved in the companion file.
    #[serde(serialize_with = "crate::model::saved_format::serialize_envelope_recipe")]
    pub recipe: Recipe,
    pub export: ExportOptions,
    #[serde(flatten)]
    pub unknown: std::collections::BTreeMap<String, serde_json::Value>,
}
/// Spot removal, masks and their bitmaps (experimental), saved next to the sidecar in
/// `photo.ARW.rawmakase-local.json`, so releases before them keep reading the sidecar.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Companion {
    schema: u32,
    source: Identity,
    #[serde(flatten)]
    local: LocalEdits,
    /// Compressed bitmaps the edits refer to by hash, base64-encoded (see
    /// `storage::bitmaps`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    bitmaps: std::collections::BTreeMap<String, String>,
}
const COMPANION_SCHEMA: u32 = 1;
pub fn sidecar_path(raw: &Path) -> PathBuf {
    let mut p = raw.as_os_str().to_os_string();
    p.push(".rawmakase.json");
    p.into()
}
/// Both files an earlier release could have saved beside `raw`: its edit and
/// its spots and masks. They are only `raw`'s.
pub(super) fn companion_paths(raw: &Path) -> [PathBuf; 2] {
    [sidecar_path(raw), local_path(raw)]
}
/// Where the photo's spots and masks are saved: next to the sidecar.
fn local_path(raw: &Path) -> PathBuf {
    let mut p = raw.as_os_str().to_os_string();
    p.push(".rawmakase-local.json");
    p.into()
}
fn fallback_at(identity: &Identity, store: &Path, extension: &str) -> PathBuf {
    store
        .to_path_buf()
        .join("sidecars")
        .join(format!("{}.{extension}", identity.key()))
}
fn parse_companion(path: &Path, id: &Identity) -> Result<Companion> {
    ensure!(
        fs::metadata(path)?.len() < 16_000_000,
        "Spots and masks file too large"
    );
    let c: Companion = serde_json::from_reader(File::open(path)?)?;
    ensure!(
        c.schema <= COMPANION_SCHEMA,
        "Spots and masks saved by a newer release: preserved without changes"
    );
    ensure!(
        &c.source == id,
        "RAW identity differs from saved spots and masks: file preserved"
    );
    c.local.validate()?;
    Ok(c)
}
fn parse_sidecar(path: &Path, id: &Identity) -> Result<Sidecar> {
    ensure!(fs::metadata(path)?.len() < 16_000_000, "Sidecar too large");
    let mut v: serde_json::Value = serde_json::from_reader(File::open(path)?)?;
    migrate_recipe(&mut v)?;
    let s: Sidecar = serde_json::from_value(v)?;
    if &s.source != id {
        return Err(rawmakase_model::error::Changed::new(
            "RAW identity differs from saved edits: sidecar preserved",
        )
        .into());
    }
    s.recipe.validate()?;
    s.export.validate()?;
    Ok(s)
}
/// The edit an older release saved for `raw`: beside it, or in `store`'s
/// `sidecars` (the data folder's) when it couldn't write there, whichever is
/// newer.
pub fn load(raw: &Path, store: Option<&Path>) -> Result<Option<Sidecar>> {
    Ok(chosen(raw, store, None)?.map(|(mut sidecar, companion)| {
        if let Some(companion) = companion {
            sidecar.recipe = sidecar.recipe.with_local(companion.local);
        }
        sidecar
    }))
}
/// A photo's sidecar edit and the bitmaps its spots and masks refer to, both from
/// the store `load` chooses, for importing into the catalog.
///
/// `listing` of `raw`'s folder says whether the edit beside it exists, where it
/// can, without asking the file system.
pub(in crate::catalog) fn import(
    raw: &Path,
    store: Option<&Path>,
    listing: Option<&super::sidecar::Listing>,
) -> Result<Option<(Sidecar, Vec<bitmaps::Bitmap>)>> {
    let Some((mut sidecar, companion)) = chosen(raw, store, listing)? else {
        return Ok(None);
    };
    let mut bitmaps = Vec::new();
    if let Some(companion) = companion {
        bitmaps = companion
            .bitmaps
            .values()
            .map(|text| bitmaps::Bitmap::decompress(&bitmaps::from_base64(text)?))
            .collect::<Result<_>>()?;
        sidecar.recipe = sidecar.recipe.with_local(companion.local);
    }
    Ok(Some((sidecar, bitmaps)))
}
/// The newer of the photo's two sidecar stores, and the spots and masks saved there.
fn chosen(
    raw: &Path,
    store: Option<&Path>,
    listing: Option<&super::sidecar::Listing>,
) -> Result<Option<(Sidecar, Option<Companion>)>> {
    let id = Identity::read(raw)?;
    let primary = sidecar_path(raw);
    let backup = store.map(|store| fallback_at(&id, store, "json"));
    // Beside the photo, on its volume: the folder's listing answers where it can.
    let primary_exists = match (listing, primary.file_name()) {
        (Some(listing), Some(name)) => listing.settles(name).unwrap_or_else(|| primary.exists()),
        _ => primary.exists(),
    };
    // Validate both stores before choosing newest; never hide a conflicting primary.
    let a = if primary_exists {
        Some(parse_sidecar(&primary, &id)?)
    } else {
        None
    };
    let (b, backup) = match (store, backup) {
        (Some(store), Some(backup)) if backup.exists() => {
            (Some(parse_sidecar(&backup, &id)?), Some((store, backup)))
        }
        _ => (None, None),
    };
    let (chosen, local) = match backup {
        Some((store, backup))
            if a.is_none()
                || fs::metadata(&backup)?.modified()? > fs::metadata(&primary)?.modified()? =>
        {
            (b, fallback_at(&id, store, "local.json"))
        }
        _ => (a, local_path(raw)),
    };
    let Some(sidecar) = chosen else {
        return Ok(None);
    };
    let companion = if local.exists() {
        Some(parse_companion(&local, &id)?)
    } else {
        None
    };
    Ok(Some((sidecar, companion)))
}
/// Saves `raw`'s edit as an older release did: beside it, or in `store`'s
/// `sidecars` where its folder can't be written. RAWmakase no longer writes
/// these; the persistence tests do.
pub fn save(raw: &Path, recipe: &Recipe, export: &ExportOptions, store: &Path) -> Result<PathBuf> {
    recipe.validate()?;
    export.validate()?;
    let source = Identity::read(raw)?;
    let primary = sidecar_path(raw);
    let mut unknown = Default::default();
    if primary.exists() {
        unknown = parse_sidecar(&primary, &source)?.unknown;
    }
    let backup = fallback_at(&source, store, "json");
    if backup.exists() {
        parse_sidecar(&backup, &source)?;
    }
    // Compute the schema before splitting local edits out so mask- and
    // retouch-dependent schemas (area samples, invert_after, mask Color Grading,
    // generated spots, masked filters) are preserved in the sidecar envelope.
    let schema = schema_for(recipe);
    let (saved, local) = recipe.split_local();
    let s = Sidecar {
        schema,
        pipeline: schema,
        source: source.clone(),
        recipe: saved,
        export: export.clone(),
        unknown,
    };
    let written = match atomic_json(&primary, &s) {
        Ok(()) => primary,
        Err(e) => {
            let permission = e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(30)
            });
            if !permission {
                return Err(e);
            }
            atomic_json(&backup, &s)?;
            backup
        }
    };
    let companion = if written == sidecar_path(raw) {
        local_path(raw)
    } else {
        fallback_at(&source, store, "local.json")
    };
    save_companion(&companion, source, local)?;
    Ok(written)
}
/// Writes the spots and masks, keeping bitmaps already saved; removes the file when
/// there are none.
fn save_companion(path: &Path, source: Identity, local: LocalEdits) -> Result<()> {
    let bitmaps = if path.exists() {
        parse_companion(path, &source)?.bitmaps
    } else {
        Default::default()
    };
    if local.is_empty() && bitmaps.is_empty() {
        if path.exists() {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    atomic_json(
        path,
        &Companion {
            schema: COMPANION_SCHEMA,
            source,
            local,
            bitmaps,
        },
    )
}

#[cfg(test)]
mod tests;
