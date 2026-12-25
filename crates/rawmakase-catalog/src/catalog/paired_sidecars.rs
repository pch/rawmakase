//! Authoritative rules for non-XMP sidecar files paired with a master photo
//! (RAW+JPEG sidecars, and Lightroom-imported `THM`, `WAV`, `MP3` companions).
//!
//! `photo_sidecars` rows belong strictly to master photos (`master_id IS NULL`),
//! never store `xmp`, preserve exact on-disk extension casing, and hold at most
//! one entry per ASCII-lowercased extension per master photo.
use super::PhotoId;
use super::db::{Reads, Write, sql};
use super::sidecar::caseless;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;

/// Splits `filename` into `(stem, extension)` at the last `.`, rejecting empty
/// stems or extensions.
pub(crate) fn stem_and_ext(filename: &str) -> Option<(&str, &str)> {
    let (stem, ext) = filename.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some((stem, ext))
}

/// Canonical case- and Unicode-folded key for a filename (`sidecar::caseless`).
pub fn caseless_name(name: &str) -> String {
    caseless(OsStr::new(name))
}

/// Whether two filenames match under `sidecar::caseless` (NFKC + case fold).
pub fn same_name_caseless(a: &str, b: &str) -> bool {
    caseless(OsStr::new(a)) == caseless(OsStr::new(b))
}

/// Reconciles `existing_masters` stored in the catalog against actual
/// `read_dir` names (`disk_names`) in `dir` so a single physical file spelled
/// differently in SQLite vs `read_dir` (for example NFC vs NFD on HFS+/FAT/
/// exFAT, or differing case on APFS/NTFS) is not counted twice during stem
/// ambiguity checks.
///
/// Returns `(normalized_existing, catalog_name_by_normalized)` where
/// `catalog_name_by_normalized` maps any replaced disk spelling back to the
/// original catalog `photos.filename`. Entries already exact-present in
/// `disk_names`, missing on disk, or matching more than one entry in
/// `disk_names` are left unchanged so genuine case-sensitive duplicates remain
/// distinct and ambiguous.
pub fn normalize_existing_for_dir(
    dir: &Path,
    disk_names: &[String],
    existing_masters: &[String],
) -> (Vec<String>, HashMap<String, String>) {
    if existing_masters.is_empty() || disk_names.is_empty() {
        return (existing_masters.to_vec(), HashMap::new());
    }
    let exact_disk: HashSet<&str> = disk_names.iter().map(String::as_str).collect();
    let mut disk_by_caseless: HashMap<String, Vec<&str>> = HashMap::new();
    for name in disk_names {
        disk_by_caseless
            .entry(caseless(OsStr::new(name)))
            .or_default()
            .push(name.as_str());
    }
    let mut normalized = Vec::with_capacity(existing_masters.len());
    let mut catalog_by_normalized = HashMap::new();
    for name in existing_masters {
        if exact_disk.contains(name.as_str()) {
            normalized.push(name.clone());
            continue;
        }
        let folded = caseless(OsStr::new(name));
        if let Some(matches) = disk_by_caseless.get(&folded)
            && matches.len() == 1
            && std::fs::symlink_metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
        {
            let disk_name = matches[0].to_string();
            catalog_by_normalized.insert(disk_name.clone(), name.clone());
            normalized.push(disk_name);
            continue;
        }
        normalized.push(name.clone());
    }
    (normalized, catalog_by_normalized)
}

/// Whether `ext` is a JPEG sidecar extension (`jpg`, `jpeg`, or `jpe`,
/// case-insensitive).
pub fn is_jpeg_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("jpg")
        || ext.eq_ignore_ascii_case("jpeg")
        || ext.eq_ignore_ascii_case("jpe")
}

/// Whether `ext` is in Lightroom Classic's supported non-XMP sidecar set
/// (`jpg`, `jpeg`, `jpe`, `thm`, `wav`, `mp3`, case-insensitive).
pub fn is_allowed_ext(ext: &str) -> bool {
    is_jpeg_ext(ext)
        || ext.eq_ignore_ascii_case("thm")
        || ext.eq_ignore_ascii_case("wav")
        || ext.eq_ignore_ascii_case("mp3")
}

/// Security boundary for untrusted `.lrcat` values and stored `photo_sidecars`
/// rows: accepts only non-empty ASCII-alphanumeric extensions that are not
/// `xmp`, not any RAW extension ([`crate::storage::is_raw`]), and not the
/// master photo's own extension (case-insensitive).
pub fn is_valid_ext(master_filename: &str, ext: &str) -> bool {
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    if ext.eq_ignore_ascii_case("xmp") {
        return false;
    }
    let probe = format!("a.{ext}");
    if crate::storage::is_raw(Path::new(&probe)) {
        return false;
    }
    let Some((_, master_ext)) = stem_and_ext(master_filename) else {
        return false;
    };
    !master_ext.eq_ignore_ascii_case(ext)
}

/// The sidecar filename `<master_stem>.<ext>` when `ext` is valid for
/// `master_filename`.
pub fn sidecar_filename(master_filename: &str, ext: &str) -> Option<String> {
    if !is_valid_ext(master_filename, ext) {
        return None;
    }
    let (stem, _) = stem_and_ext(master_filename)?;
    Some(format!("{stem}.{ext}"))
}

/// Parses Lightroom's `AgLibraryFile.sidecarExtensions` CSV (`"JPG,xmp,WAV"`),
/// preserving original extension casing, keeping only allowed non-XMP
/// extensions valid for `master_filename`, and deduplicating case-insensitively
/// (first wins).
pub fn parse_lightroom_sidecars(master_filename: &str, raw_csv: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for raw in raw_csv.split(',') {
        let ext = raw.trim();
        if !is_allowed_ext(ext) || !is_valid_ext(master_filename, ext) {
            continue;
        }
        if seen.insert(ext.to_ascii_lowercase()) {
            out.push(ext.to_string());
        }
    }
    out
}

/// Result of pairing RAW+JPEG siblings in a single directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectoryPairing {
    /// Incoming RAW filename -> paired incoming JPEG filename.
    pub incoming_raw_jpegs: HashMap<String, String>,
    /// `(existing_catalog_master_filename, incoming_jpeg_filename)` pairs
    /// where a newly arrived JPEG attaches to an existing catalog RAW master.
    pub existing_raw_jpegs: Vec<(String, String)>,
    /// Incoming JPEG filenames paired with a RAW (incoming or existing) that
    /// must not be imported as independent `photos` rows.
    pub paired_jpegs: HashSet<String>,
}

/// Pairs incoming JPEG files with same-stem RAW masters in one directory when
/// `!treat_jpeg_separate`.
///
/// Native pairing is JPEG-only (`jpg`/`jpeg`/`jpe`) onto RAW masters
/// ([`crate::storage::is_raw`], covering proprietary RAW and DNG). A JPEG pairs
/// with a RAW iff:
/// - they share a stem by `sidecar::caseless`,
/// - the JPEG is not already an independent `photos` row in that folder,
/// - **exactly one** RAW in that folder (existing catalog masters + folder
///   files + incoming files, deduplicated by exact filename) has that stem, and
/// - **exactly one** sibling JPEG in that folder has that stem (if both
///   `IMG_0001.JPG` and `IMG_0001.jpg` exist on a case-sensitive volume, both
///   are treated as ambiguous and neither pairs).
pub fn pair_directory(
    existing_catalog_masters: &[String],
    folder_photos: &[String],
    incoming_filenames: &[String],
    treat_jpeg_separate: bool,
) -> DirectoryPairing {
    if treat_jpeg_separate {
        return DirectoryPairing::default();
    }
    let mut raws_by_stem: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut jpegs_by_stem: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut seen_raws: HashSet<&str> = HashSet::new();
    let mut seen_jpegs: HashSet<&str> = HashSet::new();

    for name in existing_catalog_masters
        .iter()
        .chain(folder_photos.iter())
        .chain(incoming_filenames.iter())
    {
        let Some((stem, ext)) = stem_and_ext(name) else {
            continue;
        };
        let stem_key = caseless(OsStr::new(stem));
        if crate::storage::is_raw(Path::new(name)) {
            if seen_raws.insert(name.as_str()) {
                raws_by_stem.entry(stem_key).or_default().push(name.clone());
            }
        } else if is_jpeg_ext(ext) && seen_jpegs.insert(name.as_str()) {
            jpegs_by_stem
                .entry(stem_key)
                .or_default()
                .push(name.clone());
        }
    }

    let existing_by_caseless: HashMap<String, &str> = existing_catalog_masters
        .iter()
        .map(|n| (caseless(OsStr::new(n)), n.as_str()))
        .collect();
    let incoming_set: HashSet<&str> = incoming_filenames.iter().map(String::as_str).collect();

    let mut result = DirectoryPairing::default();
    for (stem_key, jpegs) in jpegs_by_stem {
        if jpegs.len() != 1 {
            continue;
        }
        let jpeg = &jpegs[0];
        if existing_by_caseless.contains_key(&caseless(OsStr::new(jpeg))) {
            continue;
        }
        let Some(raws) = raws_by_stem.get(&stem_key) else {
            continue;
        };
        if raws.len() != 1 {
            continue;
        }
        let raw = &raws[0];
        if let Some(&existing_raw) = existing_by_caseless.get(&caseless(OsStr::new(raw))) {
            if incoming_set.contains(jpeg.as_str()) {
                result
                    .existing_raw_jpegs
                    .push((existing_raw.to_string(), jpeg.clone()));
                result.paired_jpegs.insert(jpeg.clone());
            }
        } else if incoming_set.contains(raw.as_str()) {
            result.incoming_raw_jpegs.insert(raw.clone(), jpeg.clone());
            if incoming_set.contains(jpeg.as_str()) {
                result.paired_jpegs.insert(jpeg.clone());
            }
        }
    }
    result
}

/// Attaches `ext` to master photo `master`, replacing any existing row whose
/// extension differs only in ASCII case so casing stays exact and unique.
/// Returns `false` if `ext` fails validation for `master_filename`.
pub(in crate::catalog) fn attach_ext(
    w: &mut Write<'_>,
    master: PhotoId,
    master_filename: &str,
    ext: &str,
) -> Result<bool> {
    if !is_valid_ext(master_filename, ext) {
        return Ok(false);
    }
    w.execute(
        sql!("DELETE FROM photo_sidecars WHERE photo=? AND LOWER(extension)=LOWER(?)"),
        &[&master, &ext],
    )?;
    w.execute(
        sql!("INSERT INTO photo_sidecars(photo, extension) VALUES(?, ?)"),
        &[&master, &ext],
    )?;
    Ok(true)
}

/// Replaces all `photo_sidecars` rows of master photo `master` with the
/// validated, case-insensitively deduplicated extensions in `exts`.
pub(in crate::catalog) fn replace_exts(
    w: &mut Write<'_>,
    master: PhotoId,
    master_filename: &str,
    exts: &[String],
) -> Result<()> {
    w.execute(sql!("DELETE FROM photo_sidecars WHERE photo=?"), &[&master])?;
    let mut seen: HashSet<String> = HashSet::new();
    for ext in exts {
        if is_valid_ext(master_filename, ext) && seen.insert(ext.to_ascii_lowercase()) {
            w.execute(
                sql!("INSERT INTO photo_sidecars(photo, extension) VALUES(?, ?)"),
                &[&master, ext],
            )?;
        }
    }
    Ok(())
}

/// Removes any `photo_sidecars` row of `master` matching `ext`
/// case-insensitively.
pub(in crate::catalog) fn detach_ext_caseless(
    w: &mut Write<'_>,
    master: PhotoId,
    ext: &str,
) -> Result<usize> {
    w.execute(
        sql!("DELETE FROM photo_sidecars WHERE photo=? AND LOWER(extension)=LOWER(?)"),
        &[&master, &ext],
    )
}

/// Reads all recorded sidecar extensions of master photo `master` in
/// deterministic order.
pub(in crate::catalog) fn read_exts(db: &impl Reads, master: PhotoId) -> Result<Vec<String>> {
    db.read(
        sql!(
            "SELECT extension FROM photo_sidecars WHERE photo=?
             ORDER BY LOWER(extension), extension"
        ),
        &[&master],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validator_rejects_traversal_xmp_raw_and_master_ext() {
        for ok in ["JPG", "jpg", "jpeg", "JPE", "THM", "WAV", "mp3"] {
            assert!(is_valid_ext("IMG_0001.CR3", ok), "{ok}");
        }
        for bad in [
            "",
            ".JPG",
            "../etc/passwd",
            "a/b",
            "a\\b",
            "JPG\0",
            "JPG ",
            " JPG",
            "jp-g",
            "jp_g",
            "xmp",
            "XMP",
            "CR3",
            "cr3",
            "NEF",
            "dng",
            "arw",
            "é",
        ] {
            assert!(!is_valid_ext("IMG_0001.CR3", bad), "should reject {bad:?}");
        }
        assert!(!is_valid_ext("IMG_0001.JPG", "jpg"));
        assert!(!is_valid_ext("NOEXT", "JPG"));
    }

    #[test]
    fn lightroom_csv_parses_preserves_case_strips_xmp_and_dedups() {
        assert_eq!(
            parse_lightroom_sidecars("IMG_0001.CR3", "JPG,xmp,WAV,mp3,THM,jpg,HEIC,../evil"),
            vec!["JPG", "WAV", "mp3", "THM"]
        );
        assert_eq!(
            parse_lightroom_sidecars("IMG_0001.DNG", " jpe , XMP , JPEG "),
            vec!["jpe", "JPEG"]
        );
        assert!(parse_lightroom_sidecars("IMG_0001.CR3", "").is_empty());
        assert!(parse_lightroom_sidecars("IMG_0001.JPG", "JPG,THM").eq(&vec!["THM"]));
    }

    #[test]
    fn pair_directory_enforces_uniqueness_and_existing_photo_rules() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        // Basic incoming pair.
        let p = pair_directory(&[], &s(&["A.CR3", "A.JPG"]), &s(&["A.CR3", "A.JPG"]), false);
        assert_eq!(
            p.incoming_raw_jpegs.get("A.CR3").map(String::as_str),
            Some("A.JPG")
        );
        assert!(p.paired_jpegs.contains("A.JPG"));
        assert!(p.existing_raw_jpegs.is_empty());

        // Separate mode pairs nothing.
        let p = pair_directory(&[], &s(&["A.CR3", "A.JPG"]), &s(&["A.CR3", "A.JPG"]), true);
        assert!(p.paired_jpegs.is_empty());

        // Case-sensitive double JPEG (JPG + jpg): ambiguous, pair neither.
        let p = pair_directory(
            &[],
            &s(&["A.CR3", "A.JPG", "A.jpg"]),
            &s(&["A.CR3", "A.JPG", "A.jpg"]),
            false,
        );
        assert!(p.paired_jpegs.is_empty());

        // Multiple RAWs with same stem (CR3 + DNG): ambiguous, pair neither.
        let p = pair_directory(
            &[],
            &s(&["A.CR3", "A.DNG", "A.JPG"]),
            &s(&["A.CR3", "A.DNG", "A.JPG"]),
            false,
        );
        assert!(p.paired_jpegs.is_empty());

        // Existing RAW master + newly dropped JPEG: attaches to existing master.
        let p = pair_directory(
            &s(&["A.CR3"]),
            &s(&["A.CR3", "A.JPG"]),
            &s(&["A.JPG"]),
            false,
        );
        assert_eq!(p.existing_raw_jpegs, vec![("A.CR3".into(), "A.JPG".into())]);
        assert!(p.paired_jpegs.contains("A.JPG"));

        // Existing independent JPEG in catalog: never paired.
        let p = pair_directory(
            &s(&["A.CR3", "A.JPG"]),
            &s(&["A.CR3", "A.JPG"]),
            &s(&["A.CR3", "A.JPG"]),
            false,
        );
        assert!(p.paired_jpegs.is_empty());

        // Non-RAW (TIFF/HEIC) never pairs with JPEG.
        let p = pair_directory(
            &[],
            &s(&["A.TIF", "A.JPG", "B.CR3", "B.HEIC"]),
            &s(&["A.TIF", "A.JPG", "B.CR3", "B.HEIC"]),
            false,
        );
        assert!(p.paired_jpegs.is_empty());
    }

    #[test]
    fn normalize_existing_for_dir_keeps_missing_and_case_sensitive_duplicates_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let lower = dir.path().join("a.cr3");
        let upper = dir.path().join("A.CR3");
        std::fs::write(&lower, b"lower").unwrap();
        std::fs::write(&upper, b"upper").unwrap();
        let disk = vec!["a.cr3".to_string(), "A.CR3".to_string()];
        // Both present on disk -> neither collapsed.
        let (norm, map) = normalize_existing_for_dir(dir.path(), &disk, &["a.cr3".to_string()]);
        assert_eq!(norm, vec!["a.cr3"]);
        assert!(map.is_empty());
        // Missing entry that is not on disk -> left unchanged, never collapsed onto A.CR3.
        let (norm2, map2) = normalize_existing_for_dir(
            dir.path(),
            &["A.CR3".to_string()],
            &["missing.cr3".to_string()],
        );
        assert_eq!(norm2, vec!["missing.cr3"]);
        assert!(map2.is_empty());
    }
}
