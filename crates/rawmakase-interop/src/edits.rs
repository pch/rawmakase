//! The edit a photo is developed with, worked out the same way wherever it is
//! needed: its saved RAWmakase edit, else its Lightroom edit, else the raw
//! defaults. Develop, Library previews, Sync Settings and Export all start from
//! here.
//!
//! The catalog reads the stored edit (`Catalog::edit_record` in `rawmakase_catalog`)
//! and [`resolve`] works it out after, so a caller can read many photos at once
//! and resolve them later, off the UI thread. A caller that chooses the source at
//! one moment and develops it at another (Develop installs a saved edit when the
//! photo's header arrives and converts a Lightroom edit once its camera profiles
//! are known; Library previews render the source their cache entry is tagged with)
//! holds a [`Start`]: the chosen source, read once, resolved when the metadata and
//! profiles are known. Each caller keeps its own policy for what an error or a
//! warning does. Upright's analysis needs the developed photo, so it is a step of
//! its own: `rawmakase_engine::develop::upright::complete`.
use crate::{
    camera_data::Metadata,
    camera_profiles::CameraProfile,
    export_settings::ExportOptions,
    model::{orientation::Orientation, recipe::Recipe},
    raw_defaults::DevelopDefaults,
    storage::Identity,
};
use anyhow::{Context, Result};
use std::{path::Path, sync::Arc};

/// A saved RAWmakase edit: the recipe, with its spots and masks, and how the
/// photo exports.
#[derive(Clone, Debug)]
pub struct SavedEdit {
    pub recipe: Recipe,
    pub export: ExportOptions,
}

/// One photo's edit as the catalog stores it, not yet read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditRecord {
    pub recipe: Option<String>,
    pub export: Option<String>,
    /// The file the recipe was saved for.
    pub identity: Option<String>,
    /// Spots and masks, saved apart from the recipe.
    pub local: Option<String>,
    /// Lightroom's develop settings, from an imported catalog.
    pub lightroom: Option<String>,
    /// The catalog's absolute orientation, independent of Develop adjustments.
    pub orientation: Option<Orientation>,
    /// Where the recipe's stored profile and calibration are read from: the
    /// catalog the record was read from, still readable on another thread or after
    /// that catalog is closed.
    pub assets: crate::storage::recipe_assets::SharedSource,
}

/// Where a photo's edit came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Saved,
    Lightroom,
    Defaults,
}

/// A photo's edit, worked out.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub recipe: Recipe,
    pub export: ExportOptions,
    pub origin: Origin,
    /// What the edit could not bring along: Lightroom settings not rendered yet, or
    /// why the chosen raw defaults could not be used.
    pub warnings: Vec<String>,
}

/// What exporting one photo needs from the catalog: its edit and the metadata the
/// file carries.
#[derive(Clone, Debug)]
pub struct PhotoRecord {
    pub edit: EditRecord,
    pub descriptive: crate::metadata::Descriptive,
    pub keywords: Vec<crate::metadata::Keyword>,
    pub rating: i32,
    pub label: String,
    /// The capture time the catalog sorts by ("2026-05-04 10:21:33.000"), empty
    /// when unknown.
    pub captured: String,
}

/// The photo an edit is checked against: the file at `path`, read when checked,
/// or, for a photo opened from its editable preview, also the identity
/// `recorded` for that preview (the catalog's row keeps it). The recorded identity stands in for the file only while
/// nothing is at `path` ([`Original::is_absent`]). A file that is there is always
/// read, so an original back online is checked as it is, even while its photo is
/// still being edited from its editable preview.
#[derive(Clone, Copy, Debug)]
pub struct Original<'a> {
    pub path: &'a Path,
    pub recorded: Option<&'a Identity>,
}
impl<'a> Original<'a> {
    /// The file at `path`, with nothing standing in for it.
    pub fn file(path: &'a Path) -> Self {
        Self {
            path,
            recorded: None,
        }
    }
    /// The photo whose original is at `path`, opened from an editable preview
    /// built from the file `recorded` names.
    pub fn recorded(path: &'a Path, recorded: &'a Identity) -> Self {
        Self {
            path,
            recorded: Some(recorded),
        }
    }
    /// The photo's identity: its file's, read now; or, only when nothing is at
    /// its path and an identity was recorded, the recorded one. A file that
    /// can't be read for any other reason is an error, as it always was.
    pub fn identity(&self) -> Result<Identity> {
        match Identity::read(self.path) {
            Ok(now) => Ok(now),
            Err(e) => match self.recorded {
                Some(recorded) if Self::is_absent(self.path) => Ok(recorded.clone()),
                _ => Err(e),
            },
        }
    }
    /// Whether nothing is at `path`, as far as the file system can say, rather
    /// than something unreadable there (a folder without permission, a network
    /// share that stopped answering). This is the one rule for when an editable
    /// preview's identity may stand in for its original, for saving and for
    /// opening alike.
    pub fn is_absent(path: &Path) -> bool {
        matches!(path.try_exists(), Ok(false))
    }
}
impl<'a> From<&'a Path> for Original<'a> {
    fn from(path: &'a Path) -> Self {
        Self::file(path)
    }
}
impl<'a> From<&'a std::path::PathBuf> for Original<'a> {
    fn from(path: &'a std::path::PathBuf) -> Self {
        Self::file(path)
    }
}

impl EditRecord {
    /// The saved RAWmakase edit, if there is one. An error when it can't be read, or
    /// when `original` is not the photo it was saved for
    /// ([`Identity::same_photo`]): the edit is then protected, never replaced by
    /// another.
    pub fn saved<'a>(&self, original: impl Into<Original<'a>>) -> Result<Option<SavedEdit>> {
        if self.recipe.is_none() {
            return Ok(None);
        }
        self.saved_for(&original.into().identity()?)
    }
    /// [`EditRecord::saved`], checked against `file`, the photo's file as
    /// read earlier, instead of reading it again: for a photo open in Develop,
    /// whose file was read when it opened.
    pub fn saved_for(&self, file: &Identity) -> Result<Option<SavedEdit>> {
        self.saved_for_with(file, &self.assets)
    }
    /// [`EditRecord::saved_for`], resolving stored profile and calibration
    /// references through `assets` instead of `self.assets`: for checks inside
    /// a database write transaction that must read from its own connection.
    pub fn saved_for_with(
        &self,
        file: &Identity,
        assets: &dyn crate::storage::recipe_assets::AssetSource,
    ) -> Result<Option<SavedEdit>> {
        let Some(recipe) = &self.recipe else {
            return Ok(None);
        };
        let saved: Identity =
            serde_json::from_str(self.identity.as_deref().context("Missing photo identity")?)?;
        if !saved.same_photo(file) {
            return Err(rawmakase_model::error::Changed::new(
                "Photo changed since this catalog edit was saved; catalog edit protected",
            )
            .into());
        }
        let recipe = crate::model::stored_recipe::from_text(assets, recipe)?;
        let recipe = recipe.with_local(local_edits(self.local.as_deref())?);
        recipe.validate()?;
        let export: ExportOptions =
            serde_json::from_str(self.export.as_deref().context("Missing export settings")?)?;
        export.validate()?;
        Ok(Some(SavedEdit { recipe, export }))
    }
    /// Parses the stored RAWmakase recipe (with local edits) without checking the
    /// photo's file on disk — used for offline preview identity and export preflight.
    pub fn stored_recipe(&self) -> Result<Option<Recipe>> {
        let Some(recipe) = &self.recipe else {
            return Ok(None);
        };
        let recipe = crate::model::stored_recipe::from_text(&self.assets, recipe)?;
        let recipe = recipe.with_local(local_edits(self.local.as_deref())?);
        recipe.validate()?;
        Ok(Some(recipe))
    }
    /// Lightroom's develop settings, when the photo has any.
    pub fn lightroom(&self) -> Option<&str> {
        self.lightroom.as_deref().filter(|text| !text.is_empty())
    }
}

/// A Lightroom edit as RAWmakase renders it, converted from Adobe Default as
/// Lightroom stores it, and the settings it can't render yet.
pub fn lightroom_edit(
    text: &str,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Result<(Recipe, Vec<String>)> {
    crate::lr_develop::convert_develop(text, m, profiles, None)
}

/// Turns a starting recipe from the file's orientation to Lightroom's. Never
/// applied to a saved recipe, which already owns its orientation and crop.
pub fn orient(recipe: &mut Recipe, m: &Metadata, target: Option<Orientation>) {
    if let Some(target) = target {
        target.relative_to(Orientation::source(m)).apply(recipe);
    }
}

/// The edit photo `record` at `path` is developed with: its saved edit, else its
/// Lightroom edit, else `defaults`. An edit that is there but can't be read is an
/// error, never the defaults.
pub fn resolve(
    record: &EditRecord,
    path: &Path,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
    defaults: &DevelopDefaults,
) -> Result<Resolved> {
    if let Some(saved) = record.saved(path)? {
        return Ok(of_saved(saved));
    }
    if let Some(text) = record.lightroom() {
        return of_lightroom(text, record.orientation, m, profiles)
            .context("Its Lightroom edit can't be read");
    }
    Ok(of_defaults(defaults, record.orientation, m, profiles))
}

/// Where a photo's starting edit comes from, chosen once and resolved when the
/// photo's metadata and camera profiles are known. The source's text and the raw
/// defaults' presets are read when it is chosen; [`Start::resolve`] reads no
/// catalog, saved edit or preset file. Settings that name a Lensfun lens still
/// resolve it against the database installed when they are applied, as everywhere.
#[derive(Clone, Debug)]
pub enum Start {
    /// A saved RAWmakase edit, read and checked against its file
    /// ([`EditRecord::saved`]).
    Saved(Box<SavedEdit>),
    /// Lightroom's develop settings, as the catalog stores them.
    Lightroom(String, Option<Orientation>),
    /// No edit: these raw defaults.
    Defaults(Arc<DevelopDefaults>, Option<Orientation>),
    /// A recipe as it is: what a Library preview's cache entry is tagged with.
    /// Unlike [`Start::Saved`] it is not checked against its file.
    Recipe(Arc<Recipe>),
    /// Adobe Default with the photo's profiles (`Recipe::with_profiles`), whatever
    /// the raw defaults are.
    AdobeDefault,
}
impl Start {
    /// Photo `record` of `original`'s source, as [`resolve`] chooses it: its saved
    /// edit (read and checked now; an error when it can't be), else its Lightroom
    /// edit, else `defaults`.
    pub fn capture<'a>(
        record: &EditRecord,
        original: impl Into<Original<'a>>,
        defaults: Arc<DevelopDefaults>,
    ) -> Result<Self> {
        if let Some(saved) = record.saved(original)? {
            return Ok(Self::Saved(Box::new(saved)));
        }
        Ok(Self::unsaved(record, defaults))
    }
    /// Like [`Self::capture`], checking a saved edit against `file` (already
    /// read off the UI thread when the photo opened) instead of reading the
    /// photo's file again on the caller's thread.
    pub fn capture_for(
        record: &EditRecord,
        file: &Identity,
        defaults: Arc<DevelopDefaults>,
    ) -> Result<Self> {
        if let Some(saved) = record.saved_for(file)? {
            return Ok(Self::Saved(Box::new(saved)));
        }
        Ok(Self::unsaved(record, defaults))
    }
    fn unsaved(record: &EditRecord, defaults: Arc<DevelopDefaults>) -> Self {
        match record.lightroom() {
            Some(text) => Self::Lightroom(text.to_owned(), record.orientation),
            None => Self::Defaults(defaults, record.orientation),
        }
    }
    /// The edit this source gives a photo with metadata `m` and camera profiles
    /// `profiles`, with what it could not bring along. An error only for a
    /// Lightroom edit or a recipe that can't be read.
    pub fn resolve(&self, m: &Metadata, profiles: &[Arc<CameraProfile>]) -> Result<Resolved> {
        Ok(match self {
            Self::Saved(saved) => of_saved((**saved).clone()),
            Self::Lightroom(text, target) => of_lightroom(text, *target, m, profiles)?,
            Self::Defaults(defaults, target) => of_defaults(defaults, *target, m, profiles),
            Self::Recipe(recipe) => Resolved {
                recipe: (**recipe).clone(),
                export: ExportOptions::default(),
                origin: Origin::Saved,
                warnings: Vec::new(),
            },
            Self::AdobeDefault => Resolved {
                recipe: Recipe::with_profiles(m, profiles),
                export: ExportOptions::default(),
                origin: Origin::Defaults,
                warnings: Vec::new(),
            },
        })
    }
}

fn of_saved(saved: SavedEdit) -> Resolved {
    Resolved {
        recipe: saved.recipe,
        export: saved.export,
        origin: Origin::Saved,
        warnings: Vec::new(),
    }
}
fn of_lightroom(
    text: &str,
    target: Option<Orientation>,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Result<Resolved> {
    let (mut recipe, warnings) = lightroom_edit(text, m, profiles)?;
    orient(&mut recipe, m, target);
    Ok(Resolved {
        recipe,
        export: ExportOptions::default(),
        origin: Origin::Lightroom,
        warnings,
    })
}
fn of_defaults(
    defaults: &DevelopDefaults,
    target: Option<Orientation>,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Resolved {
    let mut resolved = defaults.resolve(m, profiles);
    orient(&mut resolved.recipe, m, target);
    Resolved {
        recipe: resolved.recipe,
        export: ExportOptions::default(),
        origin: Origin::Defaults,
        warnings: resolved.note.into_iter().collect(),
    }
}

/// Spots and masks from their stored text; none when there is none. The catalog reads
/// them with this too.
pub fn local_edits(text: Option<&str>) -> Result<crate::model::recipe::LocalEdits> {
    let local: crate::model::recipe::LocalEdits = match text {
        Some(d) => serde_json::from_str(d)?,
        None => Default::default(),
    };
    local.validate()?;
    Ok(local)
}

#[cfg(test)]
mod orientation_tests {
    use super::*;

    // Independent EXIF oracle, in displayed coordinates (y down).
    fn displayed(exif: u8, [x, y]: [f32; 2]) -> [f32; 2] {
        match exif {
            1 => [x, y],
            2 => [1. - x, y],
            3 => [1. - x, 1. - y],
            4 => [x, 1. - y],
            5 => [y, x],
            6 => [1. - y, x],
            7 => [1. - y, 1. - x],
            8 => [y, 1. - x],
            _ => unreachable!(),
        }
    }

    #[test]
    fn every_lightroom_orientation_after_every_camera_orientation() {
        use crate::lr_develop::orientation;
        assert_eq!(orientation("?"), None);
        for source in 1..=8 {
            let m = Metadata {
                flip: [0, 1, 3, 2, 4, 6, 7, 5][source - 1],
                ..Default::default()
            };
            let source = source as u8;
            assert_eq!(Orientation::source(&m).exif(), source);
            for (exif, code) in (1..=8).zip(["AB", "BA", "CD", "DC", "CB", "BC", "AD", "DA"]) {
                let mut r = Recipe::default();
                orient(&mut r, &m, orientation(code));
                if source == exif {
                    assert_eq!(r, Recipe::default());
                }
                for p in [[0., 0.], [1., 0.], [0., 1.], [0.25, 0.625]] {
                    let [mut x, mut y] = displayed(source, p);
                    for _ in 0..r.rotation {
                        (x, y) = (1. - y, x);
                    }
                    if r.flip_x {
                        x = 1. - x;
                    }
                    if r.flip_y {
                        y = 1. - y;
                    }
                    assert_eq!([x, y], displayed(exif, p), "{source} -> {code}");
                }
            }
        }
    }
}

#[cfg(test)]
mod hdr_tests {
    use super::*;
    use crate::camera_data::{HdrSource, Source};
    use crate::color::hdr_output::HdrTransfer;

    fn hdr_file() -> Metadata {
        Metadata {
            source: Source::Rendered,
            hdr_source: Some(HdrSource {
                transfer: HdrTransfer::Pq,
                gain_map: false,
                peak: 6.,
            }),
            ..Default::default()
        }
    }

    /// A new HDR file starts as an HDR edit; a Lightroom edit of one that says
    /// nothing of HDR keeps HDR off, as it read before HDR files opened, and one that
    /// sets the limit alone does not turn HDR on either.
    #[test]
    fn only_a_new_hdr_file_starts_with_hdr_on() -> Result<()> {
        let m = hdr_file();
        let defaults = Recipe::for_new_rendered(&m);
        assert!(defaults.hdr.enabled);
        assert_eq!(defaults.hdr.limit, 3.);
        for text in ["s = { Exposure2012 = 0.5 }", "s = { HDRMaxValue = 3 }"] {
            let (recipe, _) = lightroom_edit(text, &m, &[])?;
            assert!(!recipe.hdr.enabled, "{text}");
        }
        let (on, _) = lightroom_edit("s = { HDREditMode = 1 }", &m, &[])?;
        assert!(on.hdr.enabled);
        Ok(())
    }
}

#[cfg(test)]
mod original_tests {
    use super::*;

    #[test]
    fn a_recorded_identity_stands_in_only_while_nothing_is_at_the_path() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("photo.ARW");
        let recorded = Identity {
            size: 3,
            modified_ns: 1,
            prefix_hash: "recorded".into(),
        };
        // Absent: the recorded identity, and without one, the file's error.
        assert!(Original::is_absent(&path));
        assert_eq!(Original::recorded(&path, &recorded).identity()?, recorded);
        assert!(Original::file(&path).identity().is_err());
        // Present: always the file as it is now.
        std::fs::write(&path, b"raw")?;
        assert!(!Original::is_absent(&path));
        let now = Identity::read(&path)?;
        assert_eq!(Original::recorded(&path, &recorded).identity()?, now);
        assert_eq!(Original::from(path.as_path()).identity()?, now);
        Ok(())
    }

    /// A path that can't be looked at is not absent: a folder without
    /// permission refuses, recorded identity or not.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_path_is_not_absent() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir()?;
        let folder = d.path().join("locked");
        std::fs::create_dir(&folder)?;
        let path = folder.join("photo.ARW");
        std::fs::write(&path, b"raw")?;
        let recorded = Identity::read(&path)?;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000))?;
        // Root ignores permissions, so there is nothing to test.
        let locked = std::fs::File::open(&path).is_err();
        let absent = Original::is_absent(&path);
        let identity = Original::recorded(&path, &recorded).identity();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))?;
        if locked {
            assert!(!absent);
            assert!(identity.is_err());
        }
        Ok(())
    }

    #[test]
    fn a_saved_edit_is_checked_against_the_recorded_identity_while_absent() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("photo.ARW");
        std::fs::write(&path, b"raw")?;
        let recorded = Identity::read(&path)?;
        let record = EditRecord {
            recipe: Some(serde_json::to_string(&Recipe::default())?),
            export: Some(serde_json::to_string(&ExportOptions::default())?),
            identity: Some(serde_json::to_string(&recorded)?),
            ..EditRecord::default()
        };
        std::fs::remove_file(&path)?;
        assert!(record.saved(&path).is_err());
        assert!(
            record
                .saved(Original::recorded(&path, &recorded))?
                .is_some()
        );
        // Another file at the path protects the edit, recorded identity or not.
        std::fs::write(&path, b"another raw")?;
        assert!(record.saved(Original::recorded(&path, &recorded)).is_err());
        Ok(())
    }
}
