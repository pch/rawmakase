//! The catalogs opened last, for File › Open Recent and the Catalog menu.
use crate::session::SavedCatalog;
use std::path::{Path, PathBuf};

/// How many catalogs Open Recent offers.
pub const OFFERED: usize = 10;

/// A catalog Open Recent offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentCatalog {
    pub path: PathBuf,
    /// Its file's name without the extension, followed by the folders that tell
    /// it from another catalog offered with the same name.
    pub label: String,
}

/// The catalogs opened last, newest first, the open one among them.
///
/// Offering the list never asks whether a file still exists: a catalog on a drive that
/// isn't connected stays listed, and asking could hold up the window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentCatalogs {
    catalogs: Vec<SavedCatalog>,
    /// The catalog open now, which isn't offered.
    open: Option<SavedCatalog>,
}

impl RecentCatalogs {
    /// The list as `session.json` had it, kept to its bounds, with no catalog
    /// open yet.
    pub fn from_session(saved: &[SavedCatalog]) -> Self {
        let mut recent = Self::default();
        for catalog in saved.iter().rev() {
            // An edited file may hold a path that names no file.
            if !catalog.path.is_absolute() || catalog.path.file_name().is_none() {
                continue;
            }
            recent.put_first(catalog.clone());
        }
        recent
    }

    /// The list for `session.json`.
    pub fn to_session(&self) -> Vec<SavedCatalog> {
        self.catalogs.clone()
    }

    /// The catalog at `path` is open now: puts it first, in place of the same
    /// catalog opened by another path. A path that isn't Unicode is left out:
    /// JSON can't hold it, and the whole session would fail to save.
    pub fn opened(&mut self, path: &Path) {
        self.open = listed(path);
        if let Some(mut catalog) = self.open.clone() {
            if let Some(before) = self.catalogs.iter().find(|c| same(c, &catalog)) {
                catalog.unknown = before.unknown.clone();
            }
            self.put_first(catalog);
        }
    }

    fn put_first(&mut self, catalog: SavedCatalog) {
        self.catalogs.retain(|c| !same(c, &catalog));
        self.catalogs.insert(0, catalog);
        // The open catalog isn't offered, so it doesn't count.
        self.catalogs.truncate(OFFERED + 1);
    }

    fn is_open(&self, catalog: &SavedCatalog) -> bool {
        self.open.as_ref().is_some_and(|open| same(open, catalog))
    }

    /// Forgets every catalog but the open one.
    pub fn clear(&mut self) {
        let mut catalogs = std::mem::take(&mut self.catalogs);
        catalogs.retain(|c| self.is_open(c));
        self.catalogs = catalogs;
    }

    /// The catalogs to offer: every one but the open one, newest first.
    pub fn offered(&self) -> Vec<RecentCatalog> {
        let paths: Vec<&Path> = self
            .catalogs
            .iter()
            .filter(|c| !self.is_open(c))
            .take(OFFERED)
            .map(|c| c.path.as_path())
            .collect();
        paths
            .iter()
            .map(|path| RecentCatalog {
                path: path.to_path_buf(),
                label: label(path, &paths),
            })
            .collect()
    }
}

/// The open catalog at `path` as the list keeps it, or none where it can't. A
/// path from the command line may be relative to a folder the next launch
/// doesn't start in. It is otherwise kept as it was opened, links and mapped
/// drives too: a catalog's editable previews are in a folder named after the
/// path it is opened by.
fn listed(path: &Path) -> Option<SavedCatalog> {
    let path = std::path::absolute(path).ok()?;
    path.file_name()?;
    path.to_str()?;
    // The catalog has just been read, so its file can be asked for. Where it
    // can't be told, the path alone identifies it.
    let file = path
        .canonicalize()
        .ok()
        .filter(|file| *file != path && file.to_str().is_some());
    Some(SavedCatalog {
        file,
        ..path.into()
    })
}

/// Whether `a` and `b` are one catalog: opened by the same path, or by paths
/// that led to the same file when each was opened last.
fn same(a: &SavedCatalog, b: &SavedCatalog) -> bool {
    fn file(c: &SavedCatalog) -> &Path {
        c.file.as_deref().unwrap_or(&c.path)
    }
    a.path == b.path || file(a) == file(b)
}

/// The name of the catalog at `path`, followed by as many of its folders as
/// tell it from the others in `all` with that name.
fn label(path: &Path, all: &[&Path]) -> String {
    let name = path.file_stem().unwrap_or_default();
    let namesakes: Vec<&Path> = all
        .iter()
        .copied()
        .filter(|p| *p != path && p.file_stem().unwrap_or_default() == name)
        .collect();
    let name = name.to_string_lossy();
    if namesakes.is_empty() {
        return name.into_owned();
    }
    let levels = path.components().count();
    let folders = (1..=levels)
        .map(|depth| (depth, last_folders(path, depth)))
        .find(|(depth, own)| namesakes.iter().all(|p| last_folders(p, *depth) != *own))
        .map_or_else(|| last_folders(path, 1), |(_, own)| own);
    if folders.as_os_str().is_empty() {
        name.into_owned()
    } else {
        format!("{name} — {}", folders.display())
    }
}

/// The last `depth` parts of the folder `path` is in; its root and drive are
/// parts too, so that two different folders always differ at some depth.
fn last_folders(path: &Path, depth: usize) -> PathBuf {
    let parts: Vec<_> = path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .collect();
    parts[parts.len().saturating_sub(depth)..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute path on every system.
    fn at(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }
    fn labels(recent: &RecentCatalogs) -> Vec<String> {
        recent.offered().into_iter().map(|r| r.label).collect()
    }
    /// The list a launch reads, with no catalog open yet.
    fn saved(paths: &[PathBuf]) -> RecentCatalogs {
        let catalogs: Vec<_> = paths.iter().cloned().map(SavedCatalog::from).collect();
        RecentCatalogs::from_session(&catalogs)
    }
    /// The list the launch after `recent` reads.
    fn relaunched(recent: &RecentCatalogs) -> RecentCatalogs {
        RecentCatalogs::from_session(&recent.to_session())
    }

    #[test]
    fn the_last_opened_comes_first_once_and_the_open_one_is_not_offered() {
        let mut recent = RecentCatalogs::default();
        for name in ["a.rawmakase", "b.rawmakase", "c.rawmakase", "a.rawmakase"] {
            recent.opened(&at(name));
        }
        assert_eq!(labels(&recent), ["c", "b"]);
        assert_eq!(labels(&relaunched(&recent)), ["a", "c", "b"]);
    }

    #[test]
    fn ten_others_are_offered_beside_the_open_one() {
        let mut recent = RecentCatalogs::default();
        for n in 0..20 {
            recent.opened(&at(&format!("{n}.rawmakase")));
        }
        let offered = labels(&recent);
        assert_eq!(offered.len(), OFFERED);
        assert_eq!(offered[0], "18");
        assert_eq!(recent.to_session().len(), OFFERED + 1);
        assert_eq!(relaunched(&recent).to_session(), recent.to_session());
    }

    #[test]
    fn catalogs_of_one_name_say_the_folders_that_differ() {
        let trip = at("Trip").join("Photos.rawmakase");
        let wedding = at("Wedding").join("Photos.rawmakase");
        let mut recent = saved(&[at("Home.rawmakase"), wedding, trip.clone()]);
        assert_eq!(
            labels(&recent),
            ["Home", "Photos — Wedding", "Photos — Trip"]
        );
        // Alone, its name is enough.
        recent.opened(&trip);
        assert_eq!(labels(&recent), ["Home", "Photos"]);

        let studio = |year: &str| at(year).join("Studio").join("Photos.rawmakase");
        let folders = |year: &str| Path::new(year).join("Studio").display().to_string();
        assert_eq!(
            labels(&saved(&[studio("2026"), studio("2025")])),
            [
                format!("Photos — {}", folders("2026")),
                format!("Photos — {}", folders("2025"))
            ]
        );
    }

    #[test]
    fn namesakes_differ_down_to_the_root_and_drive() {
        let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
        let at_root = root.join("Photos.rawmakase");
        let in_folder = root.join("Studio").join("Photos.rawmakase");
        assert_eq!(
            labels(&saved(&[at_root, in_folder])),
            [
                format!("Photos — {}", root.display()),
                "Photos — Studio".to_string()
            ]
        );
        #[cfg(windows)]
        assert_eq!(
            labels(&saved(&[
                r"C:\Studio\Photos.rawmakase".into(),
                r"D:\Studio\Photos.rawmakase".into(),
            ])),
            [r"Photos — C:\Studio", r"Photos — D:\Studio"]
        );
    }

    #[test]
    fn clearing_keeps_only_the_open_catalog() {
        let mut recent = RecentCatalogs::default();
        recent.opened(&at("a.rawmakase"));
        recent.opened(&at("b.rawmakase"));
        recent.clear();
        let mut recent = relaunched(&recent);
        assert_eq!(labels(&recent), ["b"]);
        recent.clear();
        assert!(recent.to_session().is_empty());
    }

    #[test]
    fn a_catalog_reached_another_way_is_listed_once() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        std::fs::create_dir(dir.join("sub"))?;
        std::fs::write(dir.join("a.rawmakase"), b"")?;
        let mut recent = RecentCatalogs::default();
        recent.opened(&dir.join("a.rawmakase"));
        recent.opened(&dir.join("sub").join("..").join("a.rawmakase"));
        assert_eq!(recent.to_session().len(), 1);
        assert!(labels(&recent).is_empty());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir, dir.join("link"))?;
            recent.opened(&dir.join("link").join("a.rawmakase"));
            assert_eq!(recent.to_session().len(), 1);
            assert!(labels(&recent).is_empty());
            // A link to the file is the same catalog, listed by the name it
            // was opened by last: its editable previews have that name.
            let (a, b) = (dir.join("a.rawmakase"), dir.join("b.rawmakase"));
            std::os::unix::fs::symlink(&a, &b)?;
            recent.opened(&b);
            assert!(labels(&recent).is_empty(), "the open catalog isn't offered");
            // The next launch knows it too.
            let mut recent = relaunched(&recent);
            assert_eq!(labels(&recent), ["b"]);
            recent.opened(&a);
            assert!(labels(&recent).is_empty());
            assert_eq!(labels(&relaunched(&recent)), ["a"]);
        }
        #[cfg(windows)]
        {
            // A junction, which needs no privilege; the path opened is kept.
            let link = dir.join("link");
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .args([&link, &dir.join("sub")])
                .output()?;
            assert!(made.status.success(), "{made:?}");
            std::fs::write(dir.join("sub").join("c.rawmakase"), b"")?;
            recent.opened(&dir.join("sub").join("c.rawmakase"));
            recent.opened(&link.join("c.rawmakase"));
            assert_eq!(labels(&recent), ["a"]);
            assert_eq!(recent.to_session()[0].path, link.join("c.rawmakase"));
        }
        Ok(())
    }

    /// What a later release adds to a catalog's entry is kept when this one
    /// saves the list, and when it opens that catalog again.
    #[test]
    fn what_this_release_does_not_know_of_a_catalog_is_kept() {
        let entry = |name: &str| serde_json::json!({ "path": at(name), "color": name });
        let text = serde_json::json!([entry("a.rawmakase"), entry("b.rawmakase")]).to_string();
        let read: Vec<SavedCatalog> = serde_json::from_str(&text).unwrap();
        let mut recent = RecentCatalogs::from_session(&read);
        recent.opened(&at("b.rawmakase"));
        assert_eq!(
            serde_json::to_value(recent.to_session()).unwrap(),
            serde_json::json!([entry("b.rawmakase"), entry("a.rawmakase")])
        );
    }

    #[test]
    fn saved_paths_that_name_no_place_are_left_out() {
        let recent = saved(&[
            "".into(),
            std::path::MAIN_SEPARATOR_STR.into(),
            "a.rawmakase".into(),
            at("b.rawmakase"),
        ]);
        assert_eq!(labels(&recent), ["b"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_path_json_cannot_hold_is_left_out() {
        use std::os::unix::ffi::OsStrExt;
        let mut recent = RecentCatalogs::default();
        recent.opened(Path::new(std::ffi::OsStr::from_bytes(b"/x/\xff.rawmakase")));
        assert!(recent.to_session().is_empty());
    }
}
