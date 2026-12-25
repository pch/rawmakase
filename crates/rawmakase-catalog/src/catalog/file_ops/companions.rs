//! Which files go with a photo: its XMP sidecars, by the rule lookup reads
//! them with (`sidecar::sidecar_candidates`), and the edit files releases
//! before the catalog saved beside it. A companion goes with its photo only
//! while that photo is the one file in its folder that reads it, and only
//! into a folder where nothing else would read it, nor the photo read
//! anything already there.
//!
//! Two comparisons, for two questions. Whether another file reads a
//! companion, or the photo would read one already there, is asked loosely
//! (`sidecar::caseless`), so the answer errs towards leaving a companion in
//! place or refusing. Which XMP and legacy edit files are the photo's
//! companions is asked strictly: a name lookup would find (one of its
//! candidate names, in another case or normalisation form), or one the
//! volume itself takes for a candidate (the same file object), never a name
//! only alike in a looser sense. Recorded paired sidecars (`extra_exts`)
//! try the same strict lookup first and fall back to `sidecar::caseless`
//! when nothing matches strictly, so carrying agrees with
//! `paired_sidecars::pair_directory`, with more than one match counted as
//! `shared`.
use super::super::folder_sync::folded;
use super::super::legacy_sidecar::companion_paths;
use super::super::paired_sidecars::{is_valid_ext, sidecar_filename, stem_and_ext};
use super::super::sidecar::{caseless, sidecar_names, sidecar_names_caseless};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Catalog paired-sidecar context for a destination folder (excluding the
/// arriving photo's own master).
#[derive(Clone, Debug, Default)]
pub(super) struct PairedContext {
    /// Caseless filenames of paired sidecars belonging to other masters in the
    /// destination folder, mapped to `(display_name, count)`.
    by_name: HashMap<String, (OsString, usize)>,
    /// Caseless stems of paired sidecars belonging to other masters in the
    /// destination folder, mapped to `(representative_display_name, count)`.
    by_stem: HashMap<String, (OsString, usize)>,
}

impl PairedContext {
    pub(super) fn insert_filename(&mut self, name: &OsStr) {
        self.by_name
            .entry(caseless(name))
            .and_modify(|(_, c)| *c += 1)
            .or_insert_with(|| (name.to_os_string(), 1));
        if let Some(text) = name.to_str()
            && let Some((stem, _)) = stem_and_ext(text)
        {
            self.by_stem
                .entry(caseless(OsStr::new(stem)))
                .and_modify(|(_, c)| *c += 1)
                .or_insert_with(|| (name.to_os_string(), 1));
        }
    }

    pub(super) fn remove_filename(&mut self, name: &OsStr) {
        let key = caseless(name);
        if let Some((_, count)) = self.by_name.get_mut(&key) {
            if *count <= 1 {
                self.by_name.remove(&key);
            } else {
                *count -= 1;
            }
        }
        if let Some(text) = name.to_str()
            && let Some((stem, _)) = stem_and_ext(text)
        {
            let stem_key = caseless(OsStr::new(stem));
            if let Some((_, count)) = self.by_stem.get_mut(&stem_key) {
                if *count <= 1 {
                    self.by_stem.remove(&stem_key);
                } else {
                    *count -= 1;
                }
            }
        }
    }

    pub(super) fn insert_master_sidecars(&mut self, master_filename: &str, exts: &[String]) {
        for ext in exts {
            if let Some(name) = sidecar_filename(master_filename, ext) {
                self.insert_filename(OsStr::new(&name));
            }
        }
    }
}

/// Whether `companion` is a non-XMP, non-legacy paired sidecar of `photo`
/// (sharing `photo`'s stem by `sidecar::caseless` with a valid sidecar
/// extension).
pub(super) fn is_paired_sidecar(photo: &OsStr, companion: &OsStr) -> bool {
    let (Some(photo_str), Some(comp_str)) = (photo.to_str(), companion.to_str()) else {
        return false;
    };
    if !crate::storage::is_photo(Path::new(photo_str)) || is_legacy_edit(photo, companion) {
        return false;
    }
    let (Some((p_stem, _)), Some((c_stem, c_ext))) =
        (stem_and_ext(photo_str), stem_and_ext(comp_str))
    else {
        return false;
    };
    is_valid_ext(photo_str, c_ext) && caseless(OsStr::new(p_stem)) == caseless(OsStr::new(c_stem))
}

/// Every name a companion of the file named `photo` could have, by `sidecar::caseless`.
fn names_of(photo: &OsStr) -> Vec<String> {
    let mut names = sidecar_names_caseless(Path::new(photo));
    names.extend(
        companion_paths(Path::new(photo))
            .iter()
            .map(|p| caseless(p.as_os_str())),
    );
    names
}

/// A folder's names, each folded once, so what a plan asks of each photo
/// there is looked up rather than asked of every name again: which names
/// are alike (by `folder_sync::folded`, by `sidecar::caseless`) and which
/// would read a file as their companion.
pub(super) struct Listing {
    names: Vec<OsString>,
    folded: HashMap<String, Vec<usize>>,
    caseless: HashMap<String, Vec<usize>>,
    /// By a companion's `caseless` name, the names reading it as their
    /// sidecar (by `sidecar::sidecar_names_caseless`), and those reading it
    /// as their earlier releases' edit file; in listing order.
    sidecar_readers: HashMap<String, Vec<usize>>,
    legacy_readers: HashMap<String, Vec<usize>>,
}

impl Listing {
    pub(super) fn new(names: Vec<OsString>) -> Self {
        let mut listing = Self {
            folded: HashMap::new(),
            caseless: HashMap::new(),
            sidecar_readers: HashMap::new(),
            legacy_readers: HashMap::new(),
            names: Vec::new(),
        };
        for name in names {
            listing.push(name);
        }
        listing
    }

    /// The keys name `name` is indexed by in each of [`Self::keyed`]'s
    /// maps.
    fn keys(name: &OsStr) -> [Vec<String>; 4] {
        let sidecars = match name.to_str() {
            Some(_) => sidecar_names_caseless(Path::new(name)),
            None => Vec::new(),
        };
        let legacy = companion_paths(Path::new(name))
            .iter()
            .map(|p| caseless(p.as_os_str()))
            .collect();
        [vec![folded(name)], vec![caseless(name)], sidecars, legacy]
    }

    fn keyed(&mut self) -> [&mut HashMap<String, Vec<usize>>; 4] {
        [
            &mut self.folded,
            &mut self.caseless,
            &mut self.sidecar_readers,
            &mut self.legacy_readers,
        ]
    }

    /// Indexes name `name` at `i`, keeping each key's places in order.
    fn index(&mut self, i: usize, name: &OsStr) {
        for (map, keys) in self.keyed().into_iter().zip(Self::keys(name)) {
            for key in keys {
                let at = map.entry(key).or_default();
                if let Err(place) = at.binary_search(&i) {
                    at.insert(place, i);
                }
            }
        }
    }

    /// Takes name `name` at `i` out of the indexes.
    fn unindex(&mut self, i: usize, name: &OsStr) {
        for (map, keys) in self.keyed().into_iter().zip(Self::keys(name)) {
            for key in keys {
                if let Some(at) = map.get_mut(&key) {
                    at.retain(|&j| j != i);
                    if at.is_empty() {
                        map.remove(&key);
                    }
                }
            }
        }
    }

    /// Adds `name`, last, as a file named so arriving there adds it.
    pub(super) fn push(&mut self, name: OsString) {
        self.index(self.names.len(), &name);
        self.names.push(name);
    }

    /// Takes out every name exactly `name`, as a file named so leaving
    /// there takes it out. The last name takes the place of each.
    pub(super) fn remove(&mut self, name: &OsStr) {
        let exact = |l: &Self| {
            Self::at(&l.folded, &folded(name))
                .iter()
                .copied()
                .find(|&i| l.names[i] == name)
        };
        while let Some(i) = exact(self) {
            let last = self.names.len() - 1;
            let gone = self.names.swap_remove(i);
            self.unindex(i, &gone);
            if i < last {
                let moved = self.names[i].clone();
                self.unindex(last, &moved);
                self.index(i, &moved);
            }
        }
    }

    /// Takes out the names after the first `len`, as [`Self::push`] added
    /// them.
    pub(super) fn truncate(&mut self, len: usize) {
        while self.names.len() > len {
            let Some(name) = self.names.pop() else { break };
            self.unindex(self.names.len(), &name);
        }
    }

    pub(super) fn names(&self) -> &[OsString] {
        &self.names
    }

    fn at<'a>(map: &'a HashMap<String, Vec<usize>>, key: &str) -> &'a [usize] {
        map.get(key).map_or(&[], Vec::as_slice)
    }

    /// The names there `sidecar::caseless` takes for `name`, in listing order.
    pub(super) fn alike(&self, name: &OsStr) -> impl Iterator<Item = &OsString> {
        Self::at(&self.caseless, &caseless(name))
            .iter()
            .map(|&i| &self.names[i])
    }

    /// The names there that would read the file named `companion` as
    /// theirs (the test helper `readers`), but for those `left_out` says are not there.
    fn readers(&self, companion: &OsStr, left_out: &dyn Fn(usize) -> bool) -> Vec<&OsString> {
        if companion.to_str().is_none() {
            return Vec::new();
        }
        let key = caseless(companion);
        let mut found: Vec<&OsString> = Self::at(&self.sidecar_readers, &key)
            .iter()
            .filter(|&&i| !left_out(i) && self.names[i] != companion)
            .map(|&i| &self.names[i])
            .collect();
        for &i in Self::at(&self.legacy_readers, &key) {
            let name = &self.names[i];
            if !left_out(i) && !found.contains(&name) {
                found.push(name);
            }
        }
        found
    }

    /// The companions of the file named `photo` there (the test helper `of`),
    /// including validated paired sidecar extensions in `extra_exts`.
    ///
    /// Paired sidecars never carry a file already in `catalog_photos_in_dir`
    /// (by `sidecar::caseless`), never carry when another RAW file in the
    /// folder shares the stem (`shared`), never sweep an unrecorded
    /// case-variant on a case-sensitive volume (when multiple entries match
    /// `folded`, at most the exact-case `<photo_stem>.<ext>` is carried when
    /// safe; otherwise `shared`), and missing-on-disk sidecars are omitted
    /// without blocking. When no folded or same-file entry matches a paired
    /// sidecar extension, lookup falls back to `sidecar::caseless` so carrying
    /// agrees with `paired_sidecars::pair_directory`, counting more than one
    /// match as `shared`.
    pub(super) fn companions(
        &self,
        photo: &OsStr,
        extra_exts: &[String],
        catalog_photos_in_dir: &HashSet<String>,
        same_file: &dyn Fn(&OsStr, &OsStr) -> bool,
    ) -> Companions {
        let mut candidates = sidecar_names(Path::new(photo));
        candidates.extend(
            companion_paths(Path::new(photo))
                .into_iter()
                .map(|p| p.into_os_string()),
        );
        let mut found = BTreeSet::new();
        for c in &candidates {
            found.extend(Self::at(&self.folded, &folded(c)));
            found.extend(
                Self::at(&self.caseless, &caseless(c))
                    .iter()
                    .filter(|&&i| same_file(&self.names[i], c)),
            );
        }
        let mut out = Companions::default();
        for name in found.into_iter().map(|i: usize| &self.names[i]) {
            if name == photo || name.to_str().is_none() {
                continue;
            }
            if self
                .readers(name, &|_| false)
                .iter()
                .all(|r| r.as_os_str() == photo)
            {
                out.carried.push(name.clone());
            } else {
                out.shared.push(name.clone());
            }
        }
        if !extra_exts.is_empty()
            && let Some(photo_str) = photo.to_str()
            && let Some((photo_stem, _)) = stem_and_ext(photo_str)
        {
            let stem_key = caseless(OsStr::new(photo_stem));
            let other_raw_shares_stem = self.names.iter().any(|n| {
                n.as_os_str() != photo
                    && n.to_str().is_some_and(|s| {
                        crate::storage::is_raw(Path::new(s))
                            && stem_and_ext(s)
                                .is_some_and(|(st, _)| caseless(OsStr::new(st)) == stem_key)
                    })
            });
            for ext in extra_exts {
                let Some(expected) = sidecar_filename(photo_str, ext) else {
                    continue;
                };
                let expected_os = OsStr::new(&expected);
                let mut matched: BTreeSet<usize> = BTreeSet::new();
                matched.extend(Self::at(&self.folded, &folded(expected_os)).iter().copied());
                matched.extend(
                    Self::at(&self.caseless, &caseless(expected_os))
                        .iter()
                        .copied()
                        .filter(|&i| same_file(&self.names[i], expected_os)),
                );
                // If no folded/same-file entry matched, fall back to
                // `sidecar::caseless` (NFKC + Unicode case fold) so pairs
                // accepted by `paired_sidecars::pair_directory` (such as
                // `Straße.CR3` + `STRASSE.JPG` on case-sensitive volumes) are
                // carried consistently, with >1 matches still treated as shared.
                if matched.is_empty() {
                    matched.extend(
                        Self::at(&self.caseless, &caseless(expected_os))
                            .iter()
                            .copied(),
                    );
                }
                let matched: Vec<&OsStr> = matched
                    .into_iter()
                    .map(|i| self.names[i].as_os_str())
                    .filter(|&n| n != photo && n.to_str().is_some())
                    .collect();
                if matched.is_empty() {
                    continue;
                }
                let push_unique = |list: &mut Vec<OsString>, name: &OsStr| {
                    if !list.iter().any(|existing| existing.as_os_str() == name) {
                        list.push(name.to_os_string());
                    }
                };
                if matched.len() > 1 {
                    if let Some(&exact) = matched.iter().find(|&&n| n == expected_os) {
                        if catalog_photos_in_dir.contains(&caseless(exact)) {
                            continue;
                        }
                        if other_raw_shares_stem {
                            push_unique(&mut out.shared, exact);
                        } else {
                            push_unique(&mut out.carried, exact);
                        }
                    } else {
                        for name in matched {
                            if !catalog_photos_in_dir.contains(&caseless(name)) {
                                push_unique(&mut out.shared, name);
                            }
                        }
                    }
                } else {
                    let name = matched[0];
                    if catalog_photos_in_dir.contains(&caseless(name)) {
                        continue;
                    }
                    if other_raw_shares_stem {
                        push_unique(&mut out.shared, name);
                    } else {
                        push_unique(&mut out.carried, name);
                    }
                }
            }
        }
        out.carried.sort();
        out.shared.sort();
        out
    }

    /// Why the file named `photo` and its `carried` companions can't arrive
    /// in a folder whose names, once everything arriving there is in, are
    /// these but for those `left_out` says are gone (the test helper
    /// `arrival_conflict`), with destination catalog paired-sidecar context
    /// `paired`.
    pub(super) fn arrival_conflict(
        &self,
        photo: &OsStr,
        carried: &[OsString],
        paired_carried: &[OsString],
        left_out: &dyn Fn(usize) -> bool,
        paired: &PairedContext,
    ) -> Option<OsString> {
        // Something already there, or arriving with another photo, the photo
        // would take for its own.
        let read: BTreeSet<usize> = names_of(photo)
            .iter()
            .flat_map(|n| Self::at(&self.caseless, n))
            .copied()
            .collect();
        let theirs = read.into_iter().find(|&i| {
            let name = &self.names[i];
            !left_out(i) && !carried.contains(name) && name != photo && name.to_str().is_some()
        });
        if let Some(i) = theirs {
            return Some(self.names[i].clone());
        }
        // Its own companions, which another file there would read too.
        for companion in carried {
            let others = self
                .readers(companion, left_out)
                .into_iter()
                .find(|r| r.as_os_str() != photo);
            if let Some(other) = others {
                return Some(other.clone());
            }
        }
        // Paired sidecar collisions with destination catalog masters.
        if let Some((sidecar, _)) = paired.by_name.get(&caseless(photo)) {
            return Some(sidecar.clone());
        }
        if let Some(photo_str) = photo.to_str()
            && crate::storage::is_raw(Path::new(photo_str))
            && let Some((stem, _)) = stem_and_ext(photo_str)
            && let Some((sidecar, _)) = paired.by_stem.get(&caseless(OsStr::new(stem)))
        {
            return Some(sidecar.clone());
        }
        for companion in paired_carried {
            if let Some((sidecar, _)) = paired.by_name.get(&caseless(companion)) {
                return Some(sidecar.clone());
            }
            if let Some(comp_str) = companion.to_str()
                && let Some((comp_stem, _)) = stem_and_ext(comp_str)
            {
                let comp_stem_key = caseless(OsStr::new(comp_stem));
                let comp_caseless = caseless(companion);
                for (i, other) in self.names.iter().enumerate() {
                    if left_out(i) || other == photo || carried.contains(other) {
                        continue;
                    }
                    if caseless(other) == comp_caseless {
                        return Some(other.clone());
                    }
                    if let Some(other_str) = other.to_str()
                        && crate::storage::is_raw(Path::new(other_str))
                        && stem_and_ext(other_str)
                            .is_some_and(|(st, _)| caseless(OsStr::new(st)) == comp_stem_key)
                    {
                        return Some(other.clone());
                    }
                }
            }
        }
        None
    }
}

/// The names in `names` that would read the file named `companion` as
/// theirs: its sidecar readers, and the file a legacy edit file is named
/// after.
#[cfg(test)]
pub(super) fn readers(companion: &OsStr, names: &[OsString]) -> Vec<OsString> {
    let listing = Listing::new(names.to_vec());
    let found = listing.readers(companion, &|_| false);
    found.into_iter().cloned().collect()
}

/// Whether the file named `name` is an edit file an earlier release saved
/// for the file named `photo`, which names that file's `Identity` inside.
pub(super) fn is_legacy_edit(photo: &OsStr, name: &OsStr) -> bool {
    name.to_str().is_some()
        && companion_paths(Path::new(photo))
            .iter()
            .any(|p| caseless(p.as_os_str()) == caseless(name))
}

/// A photo's companions in its folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Companions {
    /// Read by the photo alone: they go with it.
    pub carried: Vec<OsString>,
    /// Read by another file there too: they stay.
    pub shared: Vec<OsString>,
}

/// The companions of the file named `photo` in a folder whose listing is
/// `names`: the files named as its companions are, in another case or
/// normalisation form at most, or by a name `same_file` (whether two names
/// there are one file object) says the volume takes for one of them.
#[cfg(test)]
pub(super) fn of(
    photo: &OsStr,
    names: &[OsString],
    same_file: &dyn Fn(&OsStr, &OsStr) -> bool,
) -> Companions {
    Listing::new(names.to_vec()).companions(photo, &[], &HashSet::new(), same_file)
}

/// The name companion `companion` of the file named `photo` takes when the
/// photo is renamed `renamed`, so the same rule finds it: the photo's new
/// name (or, for a RAW's stem sidecar or paired sidecar, its new stem) and the
/// companion's own ending, in its own case (`.xmp`, `.XMP`, `.JPG`, `.jpg`).
/// `None` when `companion` isn't one of `photo`'s names.
pub(super) fn renamed(photo: &OsStr, renamed: &OsStr, companion: &OsStr) -> Option<OsString> {
    let (photo, renamed, companion) = (photo.to_str()?, renamed.to_str()?, companion.to_str()?);
    const ENDINGS: [&str; 3] = [".xmp", ".rawmakase.json", ".rawmakase-local.json"];
    let mut bases = vec![(photo.to_string(), renamed.to_string(), &ENDINGS[..])];
    if crate::storage::is_raw(Path::new(photo)) {
        let stem = |name: &str| {
            Path::new(name)
                .with_extension("")
                .to_str()
                .map(String::from)
        };
        bases.push((stem(photo)?, stem(renamed)?, &ENDINGS[..1]));
    }
    for (old, new, endings) in bases {
        for ending in endings {
            let Some(at) = companion.len().checked_sub(ending.len()) else {
                continue;
            };
            let (Some(head), Some(tail)) = (companion.get(..at), companion.get(at..)) else {
                continue;
            };
            if tail.eq_ignore_ascii_case(ending)
                && caseless(OsStr::new(head)) == caseless(OsStr::new(&old))
            {
                return Some(format!("{new}{tail}").into());
            }
        }
    }
    if let (Some((old_stem, _)), Some((new_stem, _)), Some((comp_stem, comp_ext))) = (
        stem_and_ext(photo),
        stem_and_ext(renamed),
        stem_and_ext(companion),
    ) && is_valid_ext(photo, comp_ext)
        && caseless(OsStr::new(comp_stem)) == caseless(OsStr::new(old_stem))
    {
        return Some(format!("{new_stem}.{comp_ext}").into());
    }
    None
}

/// Why the file named `photo` and its `carried` companions can't arrive in a
/// folder whose names, once everything arriving there is in, will be
/// `projected`: the name of a file there the photo would read as its
/// companion, or of one that would read a companion arriving with it.
#[cfg(test)]
pub(super) fn arrival_conflict(
    photo: &OsStr,
    carried: &[OsString],
    projected: &[OsString],
) -> Option<OsString> {
    Listing::new(projected.to_vec()).arrival_conflict(
        photo,
        carried,
        &[],
        &|_| false,
        &PairedContext::default(),
    )
}
