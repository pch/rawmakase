use super::digest::{
    BACKGROUND_TABLES, FILLED_IN_ON_OPEN, PHOTO_TABLES, UNHASHED_PHOTO_TABLES, USER_COLUMNS,
    family, placement, user_state,
};
use crate::catalog::Catalog;
use anyhow::Result;

#[test]
fn family_tables_cover_the_schema() {
    // Every table with a `photo` column or a reference to photos.
    let schema = include_str!("schema.sql");
    let mut tables = Vec::new();
    let mut current = None;
    for line in schema.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("CREATE TABLE IF NOT EXISTS ") {
            current = name.split_whitespace().next().map(str::to_string);
        } else if line.starts_with(')') {
            current = None;
        } else if let Some(table) = &current
            && (line.starts_with("photo ") || line.contains("REFERENCES photos"))
            && table != "photos"
            && !tables.contains(table)
        {
            tables.push(table.clone());
        }
    }
    let mut listed: Vec<String> = PHOTO_TABLES
        .iter()
        .map(|(t, ..)| t.to_string())
        .chain(UNHASHED_PHOTO_TABLES.iter().map(|t| (*t).to_string()))
        .collect();
    tables.sort();
    listed.sort();
    assert_eq!(listed, tables);
    for unhashed in UNHASHED_PHOTO_TABLES {
        assert!(!PHOTO_TABLES.iter().any(|(t, ..)| *t == unhashed));
    }
}

#[test]
fn a_familys_digest_changes_with_any_of_its_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.dng"), b"synthetic raw a")?;
    std::fs::write(folder.join("b.dng"), b"synthetic raw b")?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let photos = cat.photos()?;
    let (a, b) = (photos[0].id, photos[1].id);
    let digest = |cat: &Catalog, id| family(&cat.db, id).unwrap().unwrap();
    let before = digest(&cat, a);
    assert_eq!(digest(&cat, a), before);
    assert_ne!(digest(&cat, b), before);
    // Another photo's change is not this family's.
    cat.add_keywords(&[b], &[vec!["Elsewhere".into()]])?;
    assert_eq!(digest(&cat, a), before);
    // Its own rows, a copy gained, and the copy's rows all are.
    cat.add_keywords(&[a], &[vec!["Trip".into()]])?;
    let tagged = digest(&cat, a);
    assert_ne!(tagged, before);
    let copy = cat.create_virtual_copy(a)?;
    let copied = digest(&cat, a);
    assert_ne!(copied, tagged);
    cat.set_copy_name(copy, "Renamed")?;
    let renamed = digest(&cat, a);
    assert_ne!(renamed, copied);
    cat.set_note(&[copy], "A note")?;
    assert_ne!(digest(&cat, a), renamed);
    assert!(family(&cat.db, crate::catalog::PhotoId(9999))?.is_none());
    Ok(())
}

#[test]
fn user_state_covers_the_photo_columns() {
    // Every `photos` column but where the photo is and its sort key.
    let schema = include_str!("schema.sql");
    let table = schema
        .split("CREATE TABLE IF NOT EXISTS photos (")
        .nth(1)
        .and_then(|rest| rest.split(");").next())
        .unwrap();
    let mut columns: Vec<&str> = table
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    columns.retain(|c| !["folder", "filename", "captured"].contains(c));
    let mut covered = USER_COLUMNS.to_vec();
    columns.sort();
    covered.sort();
    assert_eq!(covered, columns);
    // And the query reads exactly those.
    let source = include_str!("folder_sync/digest.rs");
    let query = source
        .split("\"SELECT id, original_path")
        .nth(1)
        .and_then(|rest| rest.split("FROM photos").next())
        .unwrap();
    let mut read: Vec<&str> = ["id", "original_path"]
        .into_iter()
        .chain(query.split(',').map(str::trim).filter(|c| !c.is_empty()))
        .collect();
    read.sort();
    assert_eq!(read, covered);
    for table in BACKGROUND_TABLES.into_iter().chain([FILLED_IN_ON_OPEN]) {
        assert!(PHOTO_TABLES.iter().any(|(t, ..)| *t == table));
    }
}

#[test]
fn placement_and_user_state_change_apart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.dng"), b"synthetic raw a")?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let a = cat.photos()?[0].id;
    let place = |cat: &Catalog| placement(&cat.db, a).unwrap().unwrap();
    let user = |cat: &Catalog| user_state(&cat.db, a).unwrap().unwrap();
    let (p0, u0) = (place(&cat), user(&cat));
    // Background reads change neither.
    cat.fill_capture_times(&[(a, "2024-05-01T12:00:00".into())])?;
    cat.fill_photo_info(&[(a, None)])?;
    assert_eq!((place(&cat), user(&cat)), (p0, u0));
    // What the user does changes the user state, not the placement.
    cat.set_metadata(a, 3, 0, "")?;
    let u1 = user(&cat);
    assert_ne!(u1, u0);
    assert_eq!(place(&cat), p0);
    // A copy changes both: it is a photo of the family somewhere.
    cat.create_virtual_copy(a)?;
    let (p2, u2) = (place(&cat), user(&cat));
    assert_ne!(p2, p0);
    assert_ne!(u2, u1);
    // Where the family is changes the placement only.
    cat.db_for_tests().execute(
        "UPDATE photos SET filename='b.dng' WHERE folder IS NOT NULL",
        [],
    )?;
    assert_ne!(place(&cat), p2);
    assert_eq!(user(&cat), u2);
    assert!(placement(&cat.db, crate::catalog::PhotoId(9999))?.is_none());
    assert!(user_state(&cat.db, crate::catalog::PhotoId(9999))?.is_none());
    Ok(())
}

mod scenarios {
    use super::super::{Accepted, Applied, SyncPlan, SyncScope, scan};
    use crate::catalog::{Catalog, FolderId, PhotoId, ReadChecksum};
    use crate::storage::{ChecksumRead, FileChecksum, Identity};
    use crate::{export_settings::ExportOptions, model::recipe::Recipe};
    use anyhow::Result;
    use rawmakase_cancel::Cancel;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    /// A catalog of one root, "trip", with folders "Lisbon" and "Porto".
    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        cat: Catalog,
    }
    /// Distinct synthetic bytes, larger than the quick hash's three blocks.
    fn bytes(seed: u8) -> Vec<u8> {
        (0..300_000u32)
            .map(|i| (i as u8).wrapping_mul(seed) ^ seed)
            .collect()
    }
    fn fixture() -> Result<Fixture> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?.join("trip");
        std::fs::create_dir_all(root.join("Lisbon"))?;
        std::fs::create_dir_all(root.join("Porto"))?;
        std::fs::write(root.join("Lisbon/IMG_1001.dng"), bytes(1))?;
        std::fs::write(root.join("Lisbon/IMG_1002.dng"), bytes(2))?;
        std::fs::write(root.join("Porto/IMG_2001.dng"), bytes(3))?;
        let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
        cat.add_folder(&root)?;
        let mut f = Fixture {
            _dir: dir,
            root,
            cat,
        };
        f.checksum_all()?;
        Ok(f)
    }
    impl Fixture {
        fn checksum_all(&mut self) -> Result<()> {
            let read: Vec<ReadChecksum> = self
                .cat
                .photos()?
                .into_iter()
                .filter(|p| p.master.is_none())
                .filter_map(|p| match FileChecksum::read_full(&p.path, |_| true).ok()? {
                    ChecksumRead::Done(checksum) => Some(ReadChecksum {
                        photo: p.id,
                        folder: p.folder,
                        filename: p.filename.clone(),
                        path: p.path.clone(),
                        checksum,
                    }),
                    _ => None,
                })
                .collect();
            self.cat.save_checksums(&read)?;
            Ok(())
        }
        fn id(&self, name: &str) -> PhotoId {
            self.cat
                .photos()
                .unwrap()
                .into_iter()
                .find(|p| p.filename == name && p.master.is_none())
                .unwrap()
                .id
        }
        fn folder(&self, logical: &str) -> FolderId {
            self.cat
                .folders()
                .unwrap()
                .into_iter()
                .find(|f| f.relative == logical)
                .unwrap()
                .id
        }
        fn path_of(&self, id: PhotoId) -> PathBuf {
            self.cat
                .photos()
                .unwrap()
                .into_iter()
                .find(|p| p.id == id)
                .unwrap()
                .path
        }
        fn plan(&self, scope: SyncScope) -> Result<SyncPlan> {
            self.plan_with(scope, &|_| true)
        }
        fn plan_with(&self, scope: SyncScope, online: &dyn Fn(&Path) -> bool) -> Result<SyncPlan> {
            let inputs = self.cat.sync_inputs(scope)?;
            scan(&inputs, online, Cancel::NEVER, &|_| {})
        }
        fn apply(&mut self, plan: &SyncPlan, accepted: &Accepted) -> Result<Applied> {
            self.cat
                .apply_folder_sync(plan, accepted, &|_| true, None, &Default::default())
        }
        fn edit(&mut self, id: PhotoId) -> Result<Recipe> {
            let recipe = Recipe {
                exposure: 0.5,
                ..Default::default()
            };
            let path = self.path_of(id);
            self.cat.save_edit(
                id,
                &path,
                &crate::storage::Identity::read(&path)?,
                &recipe,
                &ExportOptions::default(),
                crate::catalog::HistoryUpdate::Keep,
            )?;
            Ok(recipe)
        }
    }
    /// Moves a file as copying to another volume does: new file, new time.
    fn copy_then_delete(from: &Path, to: &Path) -> Result<()> {
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::copy(from, to)?;
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(to)?
            .set_modified(later)?;
        std::fs::remove_file(from)?;
        Ok(())
    }

    #[test]
    fn synchronized_photos_keep_the_name_and_size_they_were_added_with() -> Result<()> {
        let mut f = fixture()?;
        let new = f.root.join("Lisbon/IMG_2000.dng");
        std::fs::write(&new, b"synthetic raw, synchronized")?;
        let plan = f.plan(SyncScope::All)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.added, 1);
        let id = f.id("IMG_2000.dng");
        assert_eq!(
            f.cat.import_facts(id)?,
            Some(("IMG_2000.dng".into(), None, Some(27), false))
        );
        // Renamed outside RAWmakase and found again: still the name it had.
        let old = f.id("IMG_1001.dng");
        let to = f.root.join("Lisbon/keep-01.dng");
        copy_then_delete(&f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let plan = f.plan(SyncScope::All)?;
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.path_of(old), to);
        assert_eq!(f.cat.import_facts(old)?.unwrap().0, "IMG_1001.dng");
        Ok(())
    }

    /// A file moved outside RAWmakase and checked by its checksum is the file its
    /// faces were found in: it isn't scanned again. One whose scan was of another
    /// version still is.
    #[test]
    fn faces_found_follow_a_verified_move() -> Result<()> {
        let mut f = fixture()?;
        let (id, other) = (f.id("IMG_1001.dng"), f.id("IMG_1002.dng"));
        let read = |path: &Path| crate::storage::Identity::read(path).unwrap();
        let scan = |photo, identity| crate::catalog::FaceScan {
            photo,
            model: "m".into(),
            identity,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![],
        };
        let older = crate::storage::Identity {
            size: 1,
            ..read(&f.path_of(other))
        };
        f.cat.set_finds_people(true)?;
        f.cat
            .save_face_scans(&[scan(id, read(&f.path_of(id))), scan(other, older.clone())])?;
        for (name, to) in [("IMG_1001.dng", "a.dng"), ("IMG_1002.dng", "b.dng")] {
            copy_then_delete(
                &f.root.join("Lisbon").join(name),
                &f.root.join("Lisbon").join(to),
            )?;
        }
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.iter().all(|m| m.verified));
        f.apply(&plan, &plan.default_accepted())?;
        let scans = f.cat.face_scans("m")?;
        assert_eq!(scans[&id], read(&f.root.join("Lisbon/a.dng")));
        assert_eq!(scans[&other], older);
        Ok(())
    }

    /// A photo with one face found, scanned as its file is now: what grouping and
    /// the user's decisions about its faces are tried on.
    fn with_a_face(f: &mut Fixture, id: crate::catalog::PhotoId) -> Result<crate::catalog::FaceId> {
        Ok(with_faces(f, id, 1)?[0])
    }
    /// The photo with `n` faces found side by side, scanned as its file is now.
    fn with_faces(
        f: &mut Fixture,
        id: crate::catalog::PhotoId,
        n: usize,
    ) -> Result<Vec<crate::catalog::FaceId>> {
        let identity = crate::storage::Identity::read(&f.path_of(id))?;
        f.cat.set_finds_people(true)?;
        let saved = f.cat.save_face_scans(&[crate::catalog::FaceScan {
            photo: id,
            model: "m".into(),
            identity,
            size: (800, 600),
            orientation: Some(1),
            faces: (0..n)
                .map(|i| crate::catalog::FoundFace {
                    bbox: [0.05 + 0.45 * i as f32, 0.1, 0.4, 0.4],
                    score: 0.9,
                    pixels: 100.,
                    landmarks: [[0.2, 0.2]; 5],
                    embedding: vec![1., 0.],
                })
                .collect(),
        }])?;
        Ok(saved.added)
    }

    /// Grouping writes in the background, also while Synchronize's review is open:
    /// its groups and suggestions for a missing photo's faces are no change of the
    /// photo's, and its verified move still applies. So too for a face the user
    /// decided about before the scan (a person rejected, a region's name dismissed),
    /// which grouping still suggests someone for.
    #[test]
    fn review_grouping_between_scan_and_apply() -> Result<()> {
        for before in ["nothing", "rejected", "dismissed"] {
            let mut f = fixture()?;
            let id = f.id("IMG_1001.dng");
            let face = with_a_face(&mut f, id)?;
            let (ann, carl) = (f.cat.person_named("Ann")?, f.cat.person_named("Carl")?);
            match before {
                "rejected" => {
                    f.cat.reject_faces(&[face], ann)?;
                }
                "dismissed" => {
                    f.cat
                        .db_for_tests()
                        .execute("UPDATE faces SET name='' WHERE id=?1", [face.0])?;
                }
                _ => {}
            }
            copy_then_delete(
                &f.root.join("Lisbon").join("IMG_1001.dng"),
                &f.root.join("Lisbon").join("a.dng"),
            )?;
            let plan = f.plan(SyncScope::All)?;
            assert!(plan.moves.iter().any(|m| m.photo == id && m.verified));
            let known: std::collections::BTreeSet<_> = [face].into_iter().collect();
            let groups: std::collections::BTreeMap<_, _> = [(face, 7i64)].into_iter().collect();
            let suggested: std::collections::BTreeMap<_, _> = [(face, carl)].into_iter().collect();
            f.cat.save_face_grouping("m", &known, &groups, &suggested)?;
            let applied = f.apply(&plan, &plan.default_accepted())?;
            assert!(
                applied.moved.contains(&id),
                "{before}: skipped {:?}",
                applied.skipped
            );
        }
        Ok(())
    }

    /// What the user decides about a photo's faces between the scan and Apply
    /// (naming one, saying one is not someone, dismissing a region's name) is a change of the photo's: its
    /// move is left for another synchronization, as any change of its rows.
    #[test]
    fn a_face_decision_between_scan_and_apply_leaves_the_move() -> Result<()> {
        for decide in ["name", "reject", "dismiss"] {
            let mut f = fixture()?;
            let id = f.id("IMG_1001.dng");
            let face = with_a_face(&mut f, id)?;
            let ann = f.cat.person_named("Ann")?;
            copy_then_delete(
                &f.root.join("Lisbon").join("IMG_1001.dng"),
                &f.root.join("Lisbon").join("a.dng"),
            )?;
            let plan = f.plan(SyncScope::All)?;
            assert!(plan.moves.iter().any(|m| m.photo == id && m.verified));
            match decide {
                "name" => {
                    f.cat.confirm_faces(&[face], ann)?;
                }
                "reject" => {
                    f.cat.reject_faces(&[face], ann)?;
                }
                _ => {
                    f.cat
                        .db_for_tests()
                        .execute("UPDATE faces SET name='' WHERE id=?1", [face.0])?;
                }
            }
            let applied = f.apply(&plan, &plan.default_accepted())?;
            assert!(!applied.moved.contains(&id), "{decide}: moved");
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog since the scan"),
                "{decide}: {:?}",
                applied.skipped
            );
        }
        Ok(())
    }

    /// Unnaming one of two faces confirmed as the same person between the scan and
    /// Apply leaves the photo's move for another synchronization, though the
    /// person's keyword stays on the photo: only the face changed, and that is the
    /// user's change too.
    #[test]
    fn unnaming_one_of_two_faces_of_a_person_leaves_the_move() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        let faces = with_faces(&mut f, id, 2)?;
        let ann = f.cat.person_named("Ann")?;
        f.cat.confirm_faces(&faces, ann)?;
        copy_then_delete(
            &f.root.join("Lisbon").join("IMG_1001.dng"),
            &f.root.join("Lisbon").join("a.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.iter().any(|m| m.photo == id && m.verified));
        let keywords = f.cat.photo_keyword_ids()?;
        f.cat.unname_faces(&faces[..1])?;
        assert_eq!(f.cat.photo_keyword_ids()?, keywords, "Ann's keyword stays");
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(!applied.moved.contains(&id), "moved: {:?}", applied.moved);
        assert!(
            applied
                .skipped
                .iter()
                .any(|s| s.reason == "changed in the catalog since the scan"),
            "{:?}",
            applied.skipped
        );
        Ok(())
    }

    #[test]
    fn a_photo_renamed_into_a_new_folder_keeps_its_rating_keywords_and_edit() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        f.cat.set_metadata_of(&[(id, 3, 0, String::new())])?;
        f.cat.add_keywords(&[id], &[vec!["Trip".into()]])?;
        let recipe = f.edit(id)?;
        let to = f.root.join("Lisbon/selects/keep-01.dng");
        copy_then_delete(&f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let plan = f.plan(SyncScope::Folder(f.folder("Lisbon")))?;
        assert_eq!(plan.moves.len(), 1);
        assert!(plan.moves[0].verified && plan.moves[0].to == to);
        assert!(plan.additions.is_empty() && plan.missing.is_empty());
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!((applied.moved, applied.protected), (vec![id], vec![]));
        assert_eq!(f.path_of(id), to);
        let photo = f.cat.photos()?.into_iter().find(|p| p.id == id).unwrap();
        assert_eq!(
            (photo.rating, photo.keywords.as_slice()),
            (3, &["Trip".to_string()][..])
        );
        // The edit opens at the new path, its identity refreshed.
        assert_eq!(f.cat.load_edit(id, &to)?.unwrap().recipe, recipe);
        // A second sync finds nothing to do.
        let again = f.plan(SyncScope::All)?;
        assert!(again.moves.is_empty() && again.additions.is_empty() && again.missing.is_empty());
        Ok(())
    }

    /// A photo Synchronize finds moved, as a version of its file other than
    /// the one its editable preview was built from, puts the copy out of date;
    /// a photo found moved as the same file keeps its copy.
    #[test]
    fn a_photo_moved_as_another_version_puts_its_editable_preview_out_of_date() -> Result<()> {
        let mut f = fixture()?;
        let (a, b) = (f.id("IMG_1001.dng"), f.id("IMG_1002.dng"));
        // `a`'s copy is of an earlier version of its file.
        let now = Identity::read(&f.path_of(a))?;
        let earlier = Identity {
            size: now.size + 1,
            ..now
        };
        f.cat.record_editable_preview(a, &earlier)?;
        f.cat
            .record_editable_preview(b, &Identity::read(&f.path_of(b))?)?;
        for name in ["IMG_1001.dng", "IMG_1002.dng"] {
            copy_then_delete(
                &f.root.join("Lisbon").join(name),
                &f.root.join("Lisbon/selects").join(name),
            )?;
        }
        let plan = f.plan(SyncScope::Folder(f.folder("Lisbon")))?;
        assert_eq!(plan.moves.len(), 2);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.moved.len(), 2);
        assert!(f.cat.editable_preview(a)?.unwrap().out_of_date);
        assert!(!f.cat.editable_preview(b)?.unwrap().out_of_date);
        Ok(())
    }

    #[test]
    fn a_folder_listed_under_another_spelling_of_its_name_is_not_new() -> Result<()> {
        // As macOS's FAT and exFAT list a folder RAWmakase named composed:
        // decomposed, found by either (#573).
        let mut f = fixture()?;
        std::fs::create_dir(f.root.join("Lisbon/\u{c9}vora"))?;
        std::fs::write(f.root.join("Lisbon/\u{c9}vora/IMG_3001.dng"), bytes(4))?;
        f.cat.add_folder(&f.root)?;
        f.checksum_all()?;
        std::fs::rename(
            f.root.join("Lisbon/\u{c9}vora"),
            f.root.join("Lisbon/E\u{301}vora"),
        )?;
        if !f.root.join("Lisbon/\u{c9}vora/IMG_3001.dng").exists() {
            // A volume that tells the two spellings apart: two folders.
            return Ok(());
        }
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.additions.is_empty(), "{:?}", plan.additions);
        assert!(plan.missing.is_empty() && plan.moves.is_empty());
        Ok(())
    }

    #[test]
    fn a_photo_moved_to_another_catalog_folder_is_found_from_there() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1002.dng");
        let to = f.root.join("Porto/IMG_1002.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1002.dng"), &to)?;
        // Syncing Porto alone finds the file that left Lisbon.
        let plan = f.plan(SyncScope::Folder(f.folder("Porto")))?;
        assert_eq!(plan.moves.iter().map(|m| m.photo).collect::<Vec<_>>(), [id]);
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.path_of(id), to);
        Ok(())
    }

    #[test]
    fn changed_content_stays_missing_and_the_file_is_new() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let mut changed = bytes(1);
        changed[0] ^= 0xff;
        std::fs::write(f.root.join("Lisbon/IMG_1001-edited.dng"), changed)?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.is_empty() && plan.choices.is_empty());
        assert_eq!(
            plan.missing.iter().map(|m| m.photo).collect::<Vec<_>>(),
            [id]
        );
        assert_eq!(plan.additions.len(), 1);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.added, 1);
        assert_eq!(f.cat.photos()?.len(), 4);
        Ok(())
    }

    #[test]
    fn a_same_size_change_outside_the_sampled_blocks_is_not_a_match() -> Result<()> {
        let f = fixture()?;
        let id = f.id("IMG_1001.dng");
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let mut changed = bytes(1);
        // Between the start and middle blocks.
        changed[80_000] ^= 0xff;
        std::fs::write(f.root.join("Lisbon/renamed.dng"), changed)?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.is_empty() && plan.choices.is_empty());
        assert_eq!(
            plan.missing.iter().map(|m| m.photo).collect::<Vec<_>>(),
            [id]
        );
        Ok(())
    }

    #[test]
    fn two_copies_of_a_moved_photo_need_a_choice() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        let from = f.root.join("Lisbon/IMG_1001.dng");
        std::fs::copy(&from, f.root.join("Lisbon/a.dng"))?;
        std::fs::rename(&from, f.root.join("Porto/b.dng"))?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.is_empty());
        assert_eq!(plan.choices.len(), 1);
        assert_eq!(plan.choices[0].options.len(), 2);
        // Left as it is unless the user picks.
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.path_of(id), from);
        let pick = plan.choices[0].options[1].clone();
        let accepted = Accepted {
            moves: vec![(pick.photo, pick.to.clone())],
            ..Default::default()
        };
        let plan = f.plan(SyncScope::All)?;
        f.apply(&plan, &accepted)?;
        assert_eq!(f.path_of(id), pick.to);
        Ok(())
    }

    #[test]
    fn a_photo_without_a_checksum_matched_by_its_edit_is_only_probable() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        f.edit(id)?;
        f.cat
            .db_for_tests()
            .execute("DELETE FROM photo_checksums WHERE photo=?", [id.0])?;
        let to = f.root.join("Porto/IMG_1001.dng");
        copy_then_delete(&f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.moves.len(), 1);
        assert!(!plan.moves[0].verified);
        assert!(plan.default_accepted().moves.is_empty());
        let accepted = Accepted {
            moves: vec![(id, to.clone())],
            ..Default::default()
        };
        f.apply(&plan, &accepted)?;
        assert_eq!(f.path_of(id), to);
        // Not verified, but the same photo (`Identity::same_photo`): its edit
        // still applies, whatever the copy's modification time.
        assert!(f.cat.load_edit(id, &to)?.is_some());
        Ok(())
    }

    #[test]
    fn an_edit_already_protected_stays_protected_after_a_verified_move() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        f.edit(id)?;
        // The file's bytes changed after the edit was saved; the checksum is
        // of the new version.
        let from = f.root.join("Lisbon/IMG_1001.dng");
        let mut bytes = std::fs::read(&from)?;
        bytes[16] ^= 0xff;
        std::fs::write(&from, bytes)?;
        f.checksum_all()?;
        let to = f.root.join("Lisbon/moved.dng");
        copy_then_delete(&from, &to)?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves[0].verified);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.protected, [id]);
        assert!(f.cat.load_edit(id, &to).is_err());
        Ok(())
    }

    #[test]
    fn virtual_copies_move_with_their_master_and_keep_their_edits() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        let copy = f.cat.create_virtual_copy(id)?;
        let recipe = f.edit(copy)?;
        let to = f.root.join("Porto/IMG_1001.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let plan = f.plan(SyncScope::All)?;
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.path_of(copy), to);
        assert_eq!(f.cat.load_edit(copy, &to)?.unwrap().recipe, recipe);
        Ok(())
    }

    #[test]
    fn a_family_changed_after_the_scan_is_skipped() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        let copy = f.cat.create_virtual_copy(id)?;
        let to = f.root.join("Porto/IMG_1001.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let plan = f.plan(SyncScope::All)?;
        // Set Copy as Master during the review.
        f.cat.set_copy_as_master(copy)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.moved.is_empty());
        assert_eq!(applied.skipped.len(), 1);
        // A keyword added: the family differs from what was reviewed.
        let plan = f.plan(SyncScope::All)?;
        f.cat.add_keywords(&[copy], &[vec!["Late".into()]])?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.moved.is_empty());
        // As reviewed, it moves.
        let plan = f.plan(SyncScope::All)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.moved, [copy]);
        assert_eq!(f.path_of(id), to);
        Ok(())
    }

    #[test]
    fn a_file_changed_or_an_old_path_back_since_the_scan_is_skipped() -> Result<()> {
        let mut f = fixture()?;
        let from = f.root.join("Lisbon/IMG_1001.dng");
        let to = f.root.join("Porto/IMG_1001.dng");
        std::fs::rename(&from, &to)?;
        let plan = f.plan(SyncScope::All)?;
        std::fs::copy(&to, &from)?;
        assert!(f.apply(&plan, &plan.default_accepted())?.moved.is_empty());
        std::fs::remove_file(&from)?;
        let plan = f.plan(SyncScope::All)?;
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
        std::fs::File::options()
            .write(true)
            .open(&to)?
            .set_modified(later)?;
        assert!(f.apply(&plan, &plan.default_accepted())?.moved.is_empty());
        Ok(())
    }

    #[test]
    fn removing_missing_photos_takes_their_copies_and_spares_the_open_one() -> Result<()> {
        let mut f = fixture()?;
        let (a, b) = (f.id("IMG_1001.dng"), f.id("IMG_1002.dng"));
        let copy = f.cat.create_virtual_copy(a)?;
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        std::fs::remove_file(f.root.join("Lisbon/IMG_1002.dng"))?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.missing.len(), 2);
        let accepted = Accepted {
            removals: vec![a, b],
            ..Default::default()
        };
        let applied =
            f.cat
                .apply_folder_sync(&plan, &accepted, &|_| true, Some(b), &Default::default())?;
        let mut removed = applied.removed.clone();
        removed.sort();
        let mut expected = vec![a, copy];
        expected.sort();
        assert_eq!(removed, expected);
        assert_eq!(applied.skipped.len(), 1);
        assert!(f.cat.photos()?.iter().any(|p| p.id == b));
        let left: i64 = f.cat.db_for_tests().query_row(
            "SELECT count(*) FROM photo_checksums WHERE photo=?",
            [a.0],
            |r| r.get(0),
        )?;
        assert_eq!(left, 0);
        Ok(())
    }

    #[test]
    fn nothing_is_missing_where_the_volume_is_offline() -> Result<()> {
        let f = fixture()?;
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let plan = f.plan_with(SyncScope::All, &|_| false)?;
        assert!(plan.missing.is_empty() && plan.moves.is_empty());
        // A root that isn't there at all: unavailable, never missing.
        std::fs::rename(&f.root, f.root.with_file_name("elsewhere"))?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.missing.is_empty() && plan.gone_folders.is_empty());
        Ok(())
    }

    #[test]
    fn a_folder_located_apart_under_an_offline_root_is_scanned() -> Result<()> {
        let mut f = fixture()?;
        let porto = f.folder("Porto");
        let apart = f.root.with_file_name("porto-elsewhere");
        std::fs::rename(f.root.join("Porto"), &apart)?;
        f.cat.relink_folder(porto, &apart)?;
        // The root itself goes offline.
        std::fs::rename(&f.root, f.root.with_file_name("gone"))?;
        let id = f.id("IMG_2001.dng");
        std::fs::rename(apart.join("IMG_2001.dng"), apart.join("renamed.dng"))?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.moves.iter().map(|m| m.photo).collect::<Vec<_>>(), [id]);
        assert!(plan.missing.is_empty());
        Ok(())
    }

    #[test]
    fn a_renamed_directory_moves_its_photos_and_its_empty_folder_goes() -> Result<()> {
        let mut f = fixture()?;
        let lisbon = f.folder("Lisbon");
        std::fs::rename(f.root.join("Lisbon"), f.root.join("Lisbon 2026"))?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.moves.len(), 2);
        assert_eq!(plan.gone_folders, [lisbon]);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.folders_removed, [lisbon]);
        let folders: Vec<String> = f.cat.folders()?.into_iter().map(|f| f.relative).collect();
        assert!(folders.contains(&"Lisbon 2026".to_string()));
        assert!(!folders.contains(&"Lisbon".to_string()));
        Ok(())
    }

    #[test]
    fn a_copy_of_a_present_photo_is_offered_unticked() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        std::fs::copy(
            f.root.join("Lisbon/IMG_1001.dng"),
            f.root.join("Lisbon/IMG_1001 copy.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.additions.len(), 1);
        assert_eq!(plan.additions[0].copy_of, [id]);
        assert!(f.apply(&plan, &plan.default_accepted())?.added == 0);
        Ok(())
    }

    #[test]
    fn new_files_are_added_with_their_metadata() -> Result<()> {
        let mut f = fixture()?;
        let file = f.root.join("Lisbon/new/IMG_3001.dng");
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, bytes(9))?;
        std::fs::write(
            f.root.join("Lisbon/new/IMG_3001.dng.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/>
            </rdf:RDF></x:xmpmeta>"#,
        )?;
        let plan = f.plan(SyncScope::All)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.added, 1);
        let added = f.id("IMG_3001.dng");
        let photo = f.cat.photos()?.into_iter().find(|p| p.id == added).unwrap();
        assert_eq!((photo.rating, photo.path), (4, file));
        Ok(())
    }

    /// Issue #941: a root stored under another spelling of its path than
    /// the disk's own, as a Lightroom catalog or an earlier release may have
    /// it. Here that is a symbolic link; on Windows, the path without the
    /// `\\?\` prefix that the disk's own spelling has.
    #[test]
    fn a_root_stored_under_another_spelling_gets_its_new_and_moved_photos() -> Result<()> {
        let mut f = fixture()?;
        #[cfg(unix)]
        let spelled = {
            let link = f._dir.path().join("link");
            std::os::unix::fs::symlink(&f.root, &link)?;
            link
        };
        #[cfg(windows)]
        let spelled = PathBuf::from(
            f.root
                .to_string_lossy()
                .strip_prefix(r"\\?\")
                .expect("a canonical path")
                .to_string(),
        );
        assert_ne!(spelled, f.root);
        f.cat.db_for_tests().execute(
            "UPDATE roots SET original_path=?",
            [spelled.to_string_lossy()],
        )?;
        let moved = f.id("IMG_2001.dng");
        copy_then_delete(
            &f.root.join("Porto/IMG_2001.dng"),
            &f.root.join("Lisbon/IMG_2001.dng"),
        )?;
        std::fs::write(f.root.join("Lisbon/IMG_1003.dng"), bytes(7))?;
        std::fs::create_dir(f.root.join("Lisbon/new"))?;
        std::fs::write(f.root.join("Lisbon/new/IMG_3001.dng"), bytes(8))?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.not_checked.is_empty(), "{:?}", plan.not_checked);
        assert_eq!(plan.additions.len(), 2, "{:?}", plan.additions);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
        assert_eq!((applied.added, applied.moved), (2, vec![moved]));
        assert_eq!(f.path_of(moved), spelled.join("Lisbon/IMG_2001.dng"));
        assert_eq!(
            f.path_of(f.id("IMG_3001.dng")),
            spelled.join("Lisbon/new/IMG_3001.dng")
        );
        Ok(())
    }

    /// A directory spelled through the root's stored link, below a folder
    /// located apart at the link's target, goes to that folder: the more
    /// specific location wins whichever spelling matched.
    #[cfg(unix)]
    #[test]
    fn a_location_found_only_as_the_disk_spells_it_still_wins() -> Result<()> {
        use crate::catalog::ingest::{Matched, Matcher, Place};
        let mut f = fixture()?;
        let link = f._dir.path().join("link");
        std::os::unix::fs::symlink(&f.root, &link)?;
        std::fs::create_dir_all(f.root.join("Other/new"))?;
        let porto = f.folder("Porto");
        f.cat.relink_folder(porto, &f.root.join("Other"))?;
        f.cat
            .db_for_tests()
            .execute("UPDATE roots SET original_path=?", [link.to_string_lossy()])?;
        let directory = link.join("Other/new");
        let placed = Matcher::new(&f.cat)?.place(&directory, &directory, &[]);
        assert!(
            matches!(&placed, Matched::Place(Place::Folder(_, logical)) if logical == "Porto/new"),
            "{}",
            match placed {
                Matched::Place(Place::Folder(_, l)) => l,
                _ => "not a folder".into(),
            }
        );
        Ok(())
    }

    /// A catalog folder reached through a symbolic link keeps the photos
    /// synchronized into it: the folder is the one the catalog names, not
    /// the one the link points to.
    #[cfg(unix)]
    #[test]
    fn a_new_photo_in_a_folder_behind_a_link_joins_that_folder() -> Result<()> {
        let mut f = fixture()?;
        let old = f.id("IMG_1001.dng");
        std::fs::rename(f.root.join("Lisbon"), f.root.join("Actual"))?;
        std::os::unix::fs::symlink(f.root.join("Actual"), f.root.join("Lisbon"))?;
        std::fs::write(f.root.join("Lisbon/IMG_1003.dng"), bytes(7))?;
        let lisbon = f.folder("Lisbon");
        let plan = f.plan(SyncScope::Folder(lisbon))?;
        assert_eq!(plan.additions.len(), 1, "{:?}", plan.additions);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
        assert_eq!(applied.added, 1);
        let photos = f.cat.photos()?;
        let folder_of = |id| photos.iter().find(|p| p.id == id).unwrap().folder;
        assert_eq!(folder_of(f.id("IMG_1003.dng")), lisbon);
        assert_eq!(folder_of(old), lisbon);
        Ok(())
    }

    #[test]
    fn a_checksum_replaced_after_the_scan_skips_the_move() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        std::fs::rename(
            f.root.join("Lisbon/IMG_1001.dng"),
            f.root.join("Porto/IMG_1001.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        // The row the match was made with is replaced, as a re-created
        // photo's would be.
        f.cat.db_for_tests().execute(
            "UPDATE photo_checksums SET full_hash='other' WHERE photo=?",
            [id.0],
        )?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.moved.is_empty());
        assert_eq!(f.path_of(id), f.root.join("Lisbon/IMG_1001.dng"));
        Ok(())
    }

    #[test]
    fn a_master_whose_copy_is_open_is_not_removed() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        let copy = f.cat.create_virtual_copy(id)?;
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let plan = f.plan(SyncScope::All)?;
        let accepted = Accepted {
            removals: vec![id],
            ..Default::default()
        };
        let applied = f.cat.apply_folder_sync(
            &plan,
            &accepted,
            &|_| true,
            Some(copy),
            &Default::default(),
        )?;
        assert!(applied.removed.is_empty());
        assert!(f.cat.photos()?.iter().any(|p| p.id == copy));
        Ok(())
    }

    #[test]
    fn a_destination_located_elsewhere_after_the_scan_skips_the_move() -> Result<()> {
        let mut f = fixture()?;
        let id = f.id("IMG_1001.dng");
        std::fs::rename(
            f.root.join("Lisbon/IMG_1001.dng"),
            f.root.join("Porto/IMG_1001.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        // Porto found elsewhere, holding other files.
        let elsewhere = f.root.with_file_name("porto-copy");
        std::fs::create_dir_all(&elsewhere)?;
        std::fs::write(elsewhere.join("IMG_1001.dng"), bytes(42))?;
        f.cat.relink_folder(f.folder("Porto"), &elsewhere)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert!(applied.moved.is_empty());
        assert_eq!(applied.skipped.len(), 1);
        assert!(f.path_of(id).ends_with("Lisbon/IMG_1001.dng"));
        Ok(())
    }

    #[test]
    fn a_present_photos_old_checksum_makes_no_copy() -> Result<()> {
        let f = fixture()?;
        let present = f.root.join("Lisbon/IMG_1001.dng");
        // A file with what IMG_1001 held, while IMG_1001 now holds other
        // bytes of the same size.
        std::fs::copy(&present, f.root.join("Lisbon/old.dng"))?;
        std::fs::write(&present, bytes(77))?;
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
        std::fs::File::options()
            .write(true)
            .open(&present)?
            .set_modified(later)?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.additions.len(), 1);
        assert!(plan.additions[0].copy_of.is_empty());
        Ok(())
    }

    #[test]
    fn a_case_only_rename_on_a_case_insensitive_volume_changes_nothing() -> Result<()> {
        let f = fixture()?;
        let from = f.root.join("Lisbon/IMG_1001.dng");
        if !f.root.join("Lisbon/img_1001.DNG").exists() {
            // A case-sensitive volume: there it is a rename like any other.
            return Ok(());
        }
        let tmp = f.root.join("Lisbon/tmp.dng");
        std::fs::rename(&from, &tmp)?;
        std::fs::rename(&tmp, f.root.join("Lisbon/img_1001.dng"))?;
        let plan = f.plan(SyncScope::All)?;
        assert!(plan.moves.is_empty() && plan.choices.is_empty());
        assert!(plan.additions.is_empty() && plan.missing.is_empty());
        Ok(())
    }

    #[test]
    fn a_new_file_changed_or_gone_after_the_scan_is_not_added() -> Result<()> {
        let mut f = fixture()?;
        let (a, b) = (
            f.root.join("Lisbon/new-a.dng"),
            f.root.join("Lisbon/new-b.dng"),
        );
        std::fs::write(&a, bytes(50))?;
        std::fs::write(&b, bytes(51))?;
        let plan = f.plan(SyncScope::All)?;
        std::fs::write(&a, bytes(52))?;
        std::fs::remove_file(&b)?;
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!((applied.added, applied.skipped.len()), (0, 2));
        Ok(())
    }

    #[test]
    fn an_offline_folder_is_reported_not_checked() -> Result<()> {
        let f = fixture()?;
        let plan = f.plan_with(SyncScope::All, &|_| false)?;
        assert!(!plan.not_checked.is_empty());
        assert!(plan.missing.is_empty());
        Ok(())
    }

    #[test]
    fn empty_folders_go_deepest_first() -> Result<()> {
        let mut f = fixture()?;
        std::fs::create_dir_all(f.root.join("Lisbon/day 2"))?;
        std::fs::write(f.root.join("Lisbon/day 2/IMG_1101.dng"), bytes(60))?;
        f.cat.add_folder(&f.root)?;
        f.checksum_all()?;
        std::fs::rename(f.root.join("Lisbon"), f.root.join("Lisboa"))?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.gone_folders.len(), 2);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.folders_removed.len(), 2);
        let folders: Vec<String> = f.cat.folders()?.into_iter().map(|f| f.relative).collect();
        assert!(!folders.iter().any(|f| f.starts_with("Lisbon")));
        Ok(())
    }

    #[test]
    fn a_copy_of_a_photo_without_a_checksum_is_still_a_copy() -> Result<()> {
        let f = fixture()?;
        let id = f.id("IMG_1001.dng");
        f.cat
            .db_for_tests()
            .execute_batch("DELETE FROM photo_checksums")?;
        std::fs::copy(
            f.root.join("Lisbon/IMG_1001.dng"),
            f.root.join("Lisbon/IMG_1001 copy.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.additions.len(), 1);
        assert_eq!(plan.additions[0].copy_of, [id]);
        Ok(())
    }

    #[test]
    fn a_new_photo_in_a_root_whose_folders_are_all_located_apart_is_found() -> Result<()> {
        let mut f = fixture()?;
        for name in ["Lisbon", "Porto"] {
            let apart = f.root.with_file_name(format!("{name}-apart"));
            std::fs::rename(f.root.join(name), &apart)?;
            f.cat.relink_folder(f.folder(name), &apart)?;
        }
        std::fs::write(f.root.join("IMG_0001.dng"), bytes(80))?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.additions.len(), 1);
        assert_eq!(plan.additions[0].file, f.root.join("IMG_0001.dng"));
        Ok(())
    }

    #[test]
    fn a_scan_stopped_on_its_last_file_gives_no_plan() -> Result<()> {
        let f = fixture()?;
        std::fs::write(f.root.join("Lisbon/new.dng"), bytes(81))?;
        let inputs = f.cat.sync_inputs(SyncScope::All)?;
        let cancel = AtomicBool::new(false);
        let stopped = scan(&inputs, &|_| true, Cancel::new(&cancel), &|_| {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed)
        });
        let stopped = stopped.unwrap_err();
        // A stop the caller asked for, not a failure, and worded as it was.
        assert!(stopped.is::<rawmakase_cancel::Cancelled>(), "{stopped:#}");
        assert_eq!(format!("{stopped:#}"), "Synchronization stopped");
        Ok(())
    }

    #[test]
    fn present_photos_are_read_only_for_unknown_files_of_their_size() -> Result<()> {
        let f = fixture()?;
        f.cat
            .db_for_tests()
            .execute_batch("DELETE FROM photo_checksums")?;
        // An unknown file no present photo shares a size with reads none.
        std::fs::write(f.root.join("Lisbon/small.dng"), b"synthetic, small")?;
        let _ = super::super::scan::take_present_reads();
        let plan = f.plan(SyncScope::All)?;
        assert!(super::super::scan::take_present_reads().is_empty());
        assert_eq!(plan.additions.len(), 1);
        assert!(plan.additions[0].copy_of.is_empty());
        // A copy of one, the size of all three, reads each of them once.
        let copy = f.root.join("Porto/copy.dng");
        std::fs::copy(f.root.join("Lisbon/IMG_1002.dng"), &copy)?;
        std::fs::write(f.root.join("Porto/other.dng"), bytes(82))?;
        let plan = f.plan(SyncScope::All)?;
        let mut read = super::super::scan::take_present_reads();
        read.sort();
        let mut expected = ["IMG_1001.dng", "IMG_1002.dng", "IMG_2001.dng"].map(|n| f.id(n));
        expected.sort();
        assert_eq!(read, expected);
        let copied = plan.additions.iter().find(|a| a.file == copy).unwrap();
        assert_eq!(copied.copy_of, [f.id("IMG_1002.dng")]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_present_photo_that_cannot_be_read_is_tried_once_per_scan() -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let f = fixture()?;
        f.cat
            .db_for_tests()
            .execute_batch("DELETE FROM photo_checksums")?;
        let unreadable = f.root.join("Lisbon/IMG_1001.dng");
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))?;
        if std::fs::File::open(&unreadable).is_ok() {
            // Running as root: permissions don't stop the read.
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644))?;
            return Ok(());
        }
        // Three unknown files of the photos' size, none a copy.
        for seed in [81, 82, 83] {
            std::fs::write(f.root.join(format!("Porto/new-{seed}.dng")), bytes(seed))?;
        }
        let _ = super::super::scan::take_present_reads();
        let plan = f.plan(SyncScope::All);
        let read = super::super::scan::take_present_reads();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644))?;
        let plan = plan?;
        let id = f.id("IMG_1001.dng");
        assert_eq!(read.iter().filter(|r| **r == id).count(), 1, "{read:?}");
        assert_eq!(read.len(), 3, "{read:?}");
        assert!(plan.not_checked.is_empty(), "{:?}", plan.not_checked);
        assert_eq!(plan.additions.len(), 3);
        assert!(plan.additions.iter().all(|a| a.copy_of.is_empty()));
        Ok(())
    }

    #[test]
    fn a_stale_checksum_does_not_match_copies_of_the_old_bytes() -> Result<()> {
        let f = fixture()?;
        // The photo's file is replaced by one of another size; the checksum
        // on record still describes the old bytes.
        let replaced = f.root.join("Lisbon/IMG_1001.dng");
        std::fs::write(&replaced, &bytes(9)[..100_000])?;
        std::fs::write(f.root.join("Lisbon/old_copy_1.dng"), bytes(1))?;
        std::fs::write(f.root.join("Lisbon/old_copy_2.dng"), bytes(1))?;
        let inputs = f.cat.sync_inputs(SyncScope::All)?;
        // No unknown file has the replacement's size, so it is never read.
        let _ = super::super::scan::take_present_reads();
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert!(super::super::scan::take_present_reads().is_empty());
        assert!(plan.not_checked.is_empty(), "{:?}", plan.not_checked);
        assert_eq!(plan.additions.len(), 2);
        assert!(plan.additions.iter().all(|a| a.copy_of.is_empty()));
        // Removing the replacement mid-scan doesn't leave either unchecked.
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|n| {
            if n == 1 {
                let _ = std::fs::remove_file(&replaced);
            }
        })?;
        assert!(plan.not_checked.is_empty(), "{:?}", plan.not_checked);
        assert_eq!(plan.additions.len(), 2);
        assert!(plan.additions.iter().all(|a| a.copy_of.is_empty()));
        Ok(())
    }

    #[test]
    fn a_replaced_photo_matches_copies_of_its_new_bytes_only() -> Result<()> {
        let f = fixture()?;
        std::fs::write(f.root.join("Lisbon/IMG_1001.dng"), &bytes(9)[..100_000])?;
        let new_copy = f.root.join("Lisbon/new_copy.dng");
        let old_copy = f.root.join("Lisbon/old_copy.dng");
        std::fs::write(&new_copy, &bytes(9)[..100_000])?;
        std::fs::write(&old_copy, bytes(1))?;
        let plan = f.plan(SyncScope::All)?;
        let id = f.id("IMG_1001.dng");
        let addition = |file: &Path| plan.additions.iter().find(|a| a.file == file).unwrap();
        assert_eq!(addition(&new_copy).copy_of, [id]);
        assert!(addition(&old_copy).copy_of.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_present_photo_with_stale_mtime_leaves_matching_files_unchecked() -> Result<()>
    {
        use std::os::unix::fs::PermissionsExt as _;
        /// Makes the file readable again however the test ends, so the
        /// temporary directory can be removed.
        struct Readable<'a>(&'a Path);
        impl Drop for Readable<'_> {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o644));
            }
        }
        let mut f = fixture()?;
        let present = f.root.join("Lisbon/present.dng");
        let missing = f.root.join("Lisbon/missing.dng");
        std::fs::write(&present, bytes(70))?;
        std::fs::write(&missing, bytes(70))?;
        f.cat.add_folder(&f.root)?;
        f.checksum_all()?;
        std::fs::remove_file(&missing)?;
        let unknown = f.root.join("Lisbon/unknown.dng");
        std::fs::copy(&present, &unknown)?;
        // The same bytes and size, but the checksum on record no longer
        // describes the file as it is now.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
        std::fs::File::options()
            .write(true)
            .open(&present)?
            .set_modified(later)?;
        let _readable = Readable(&present);
        std::fs::set_permissions(&present, std::fs::Permissions::from_mode(0o000))?;
        if std::fs::File::open(&present).is_ok() {
            // Running as root: permissions don't stop the read.
            return Ok(());
        }
        let inputs = f.cat.sync_inputs(SyncScope::All)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        // The unknown file may be a copy of the unreadable photo, so it is
        // neither the missing photo moved nor a new photo.
        assert!(plan.moves.is_empty(), "{:?}", plan.moves);
        assert!(plan.choices.is_empty(), "{:?}", plan.choices);
        assert!(plan.additions.is_empty(), "{:?}", plan.additions);
        assert_eq!(plan.not_checked.len(), 1, "{:?}", plan.not_checked);
        assert_eq!(plan.not_checked[0].path, unknown);
        Ok(())
    }

    #[test]
    fn previous_import_is_the_last_add_or_synchronize() -> Result<()> {
        let mut f = fixture()?;
        assert_eq!(f.cat.previous_import()?.len(), 3);
        let file = f.root.join("Porto/IMG_2002.dng");
        std::fs::write(&file, bytes(70))?;
        let plan = f.plan(SyncScope::Root(f.cat.roots()?[0].0))?;
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.cat.previous_import()?, [f.id("IMG_2002.dng")]);
        // Adding the folder again adds nothing: Previous Import is empty.
        f.cat.add_folder(&f.root)?;
        assert!(f.cat.previous_import()?.is_empty());
        // So does a synchronization that only relinks.
        std::fs::write(f.root.join("Porto/IMG_2003.dng"), bytes(71))?;
        let plan = f.plan(SyncScope::All)?;
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.cat.previous_import()?.len(), 1);
        f.checksum_all()?;
        std::fs::rename(
            f.root.join("Porto/IMG_2003.dng"),
            f.root.join("Porto/renamed.dng"),
        )?;
        let plan = f.plan(SyncScope::All)?;
        assert_eq!(plan.moves.len(), 1);
        let accepted = Accepted {
            moves: plan.moves.iter().map(|m| (m.photo, m.to.clone())).collect(),
            ..Default::default()
        };
        f.apply(&plan, &accepted)?;
        assert!(f.cat.previous_import()?.is_empty());
        // And one whose new files all changed before it applied.
        std::fs::write(f.root.join("Porto/IMG_2004.dng"), bytes(72))?;
        let plan = f.plan(SyncScope::All)?;
        f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(f.cat.previous_import()?.len(), 1);
        std::fs::write(f.root.join("Porto/IMG_2005.dng"), bytes(73))?;
        let plan = f.plan(SyncScope::All)?;
        std::fs::remove_file(f.root.join("Porto/IMG_2005.dng"))?;
        f.apply(&plan, &plan.default_accepted())?;
        assert!(f.cat.previous_import()?.is_empty());
        Ok(())
    }

    #[test]
    fn skips_photos_involved_in_unresolved_file_operations_and_leaves_them_for_recovery()
    -> Result<()> {
        use crate::catalog::file_ops::{self, FileOp, ItemResult, Trash, TrashError, TrashReceipt};
        struct NoTrash;
        impl Trash for NoTrash {
            fn trash(&self, _: &Path) -> Result<TrashReceipt, TrashError> {
                Err(TrashError::Unsupported)
            }
        }
        let mut f = fixture()?;
        let a = f.id("IMG_1001.dng");
        let b = f.id("IMG_1002.dng");
        let root_id = f.cat.roots()?[0].0;
        // Start a file operation moving `a` from Lisbon to Porto whose catalog
        // update fails, leaving `a` in an unresolved `needs_recovery` state
        // with its file already on disk in Porto.
        f.cat.db_for_tests().execute_batch(
            "CREATE TEMP TRIGGER fail_photo_update
             BEFORE UPDATE ON photos
             BEGIN SELECT RAISE(ABORT, 'simulated crash'); END;",
        )?;
        let planned = file_ops::plan(
            &f.cat,
            FileOp::MovePhotos {
                photos: vec![a],
                root: root_id,
                to: "Porto".into(),
            },
        )?;
        let outcome = file_ops::execute(&mut f.cat, planned.confirm(), &NoTrash, Cancel::NEVER)?;
        assert!(matches!(
            outcome.items[0].result,
            ItemResult::NeedsRecovery(_)
        ));
        f.cat
            .db_for_tests()
            .execute_batch("DROP TRIGGER fail_photo_update;")?;

        // Move unrelated photo `b` outside the app too, and also verify
        // Folder Sync works without acquiring OperationLock.
        let b_to = f.root.join("Porto/IMG_1002_moved.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1002.dng"), &b_to)?;
        let other = Catalog::open(f.cat.location())?;
        let held = crate::catalog::file_ops::try_acquire_for_sidecar(&other)?;

        // Folder Sync scans and sees both `a` and `b` moved. Accept moving both,
        // and verify `a` is skipped while `b` moves cleanly.
        let plan = f.plan(SyncScope::All)?;
        let accepted = plan.default_accepted();
        assert!(
            accepted.moves.iter().any(|(id, _)| *id == a),
            "expected scan to see moved file for a: {:?}",
            plan.moves
        );
        assert!(
            accepted.moves.iter().any(|(id, _)| *id == b),
            "expected scan to see moved file for b: {:?}",
            plan.moves
        );
        let applied = f.apply(&plan, &accepted)?;
        assert!(
            !applied.moved.contains(&a),
            "unresolved file-op photo must not be moved by Folder Sync"
        );
        assert!(
            applied.moved.contains(&b),
            "unrelated photo must still move even when another op is unresolved"
        );
        assert!(
            applied
                .skipped
                .iter()
                .any(|s| s.path == f.root.join("Lisbon/IMG_1001.dng")),
            "expected unresolved photo to be reported in skipped: {:?}",
            applied.skipped
        );

        // Also test removal: scanning only Lisbon sees `a` as missing; accepting
        // its removal must skip it too.
        let lisbon_plan = f.plan(SyncScope::Folder(f.folder("Lisbon")))?;
        assert!(
            lisbon_plan.missing.iter().any(|m| m.photo == a),
            "expected Lisbon scan to report a as missing: {:?}",
            lisbon_plan.missing
        );
        let applied_remove = f.apply(
            &lisbon_plan,
            &Accepted {
                removals: vec![a],
                ..Default::default()
            },
        )?;
        assert!(
            !applied_remove.removed.contains(&a),
            "unresolved file-op photo must not be removed by Folder Sync"
        );
        assert!(
            applied_remove
                .skipped
                .iter()
                .any(|s| s.path == f.root.join("Lisbon/IMG_1001.dng")),
            "expected unresolved photo removal to be reported in skipped: {:?}",
            applied_remove.skipped
        );

        // Release the other window's lock and run recovery: `a` recovers cleanly
        // to Porto/IMG_1001.dng.
        drop(held);
        let recovery = file_ops::recover(&mut f.cat, &NoTrash)?;
        assert!(recovery.unfinished.is_empty(), "{:?}", recovery.unfinished);
        assert_eq!(f.path_of(a), f.root.join("Porto/IMG_1001.dng"));
        assert_eq!(f.path_of(b), b_to);
        Ok(())
    }

    #[test]
    fn a_folder_sync_digests_only_acted_on_families() -> Result<()> {
        let mut f = fixture()?;
        let lisbon = f.folder("Lisbon");
        let porto = f.folder("Porto");
        let a = f.id("IMG_1001.dng");
        let b = f.id("IMG_1002.dng");

        // An in-sync folder computes no family digests at all.
        let _ = super::super::digest::take_family_digests();
        let plan = f.plan(SyncScope::Folder(lisbon))?;
        assert!(plan.moves.is_empty() && plan.missing.is_empty() && plan.additions.is_empty());
        assert_eq!(super::super::digest::take_family_digests(), Vec::new());

        // One missing photo in Lisbon digests only that photo, not the rest of the catalog.
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let _ = super::super::digest::take_family_digests();
        let plan = f.plan(SyncScope::Folder(lisbon))?;
        assert_eq!(
            plan.missing.iter().map(|m| m.photo).collect::<Vec<_>>(),
            [a]
        );
        assert_eq!(super::super::digest::take_family_digests(), vec![a]);

        // Moving a photo from Lisbon into Porto and syncing Porto digests only that moved photo.
        let to = f.root.join("Porto/IMG_1002.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1002.dng"), &to)?;
        let _ = super::super::digest::take_family_digests();
        let plan = f.plan(SyncScope::Folder(porto))?;
        assert_eq!(plan.moves.iter().map(|m| m.photo).collect::<Vec<_>>(), [b]);
        assert_eq!(super::super::digest::take_family_digests(), vec![b]);
        let applied = f.apply(&plan, &plan.default_accepted())?;
        assert_eq!(applied.moved, [b]);
        assert_eq!(f.path_of(b), to);
        Ok(())
    }

    #[test]
    fn a_photo_changed_during_the_scan_is_skipped_with_clear_reason() -> Result<()> {
        // Case 1: master row changes (virtual copy promoted) between sync_inputs and scan.
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            let copy = f.cat.create_virtual_copy(a)?;
            let to = f.root.join("Porto/IMG_1001.dng");
            std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
            let inputs = f.cat.sync_inputs(SyncScope::All)?;
            f.cat.set_copy_as_master(copy)?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan.moves.len(), 1);
            let applied = f.apply(&plan, &plan.default_accepted())?;
            assert!(applied.moved.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        // Case 2: checksum deleted between sync_inputs and scan.
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            let to = f.root.join("Porto/IMG_1001.dng");
            std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
            let inputs = f.cat.sync_inputs(SyncScope::All)?;
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_checksums WHERE photo=?", [a.0])?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            let applied = f.apply(&plan, &plan.default_accepted())?;
            assert!(applied.moved.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        // Case 3: folder relocated between sync_inputs and scan for a missing photo.
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            let lisbon = f.folder("Lisbon");
            std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
            let inputs = f.cat.sync_inputs(SyncScope::Folder(lisbon))?;
            let apart = f.root.with_file_name("Lisbon-relocated");
            std::fs::create_dir_all(&apart)?;
            f.cat.relink_folder(lisbon, &apart)?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan.missing.len(), 1);
            let applied = f.apply(
                &plan,
                &Accepted {
                    removals: vec![a],
                    ..Default::default()
                },
            )?;
            assert!(applied.removed.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        // Case 4: edit identity changes during the scan for a photo without a full checksum.
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            let _ = f.edit(a)?;
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_checksums WHERE photo=?", [a.0])?;
            let to = f.root.join("Porto/IMG_1001.dng");
            std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
            let inputs = f.cat.sync_inputs(SyncScope::All)?;
            f.cat
                .db_for_tests()
                .execute("UPDATE photos SET identity = NULL WHERE id = ?", [a.0])?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan.moves.len(), 1);
            let applied = f.apply(
                &plan,
                &Accepted {
                    moves: vec![(a, to)],
                    ..Default::default()
                },
            )?;
            assert!(applied.moved.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        // Case 5: older-release ID reuse during the scan (photo_uuids deleted/replaced
        // while reusing the same row id, folder and filename, with no checksum or edit).
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_checksums WHERE photo=?", [a.0])?;
            std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
            let inputs = f.cat.sync_inputs(SyncScope::All)?;
            // Simulate an older release deleting the photo (cascading photo_uuids)
            // and inserting a different photo reusing the same id, folder and filename.
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_uuids WHERE photo=?", [a.0])?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan.missing.len(), 1);
            let applied = f.apply(
                &plan,
                &Accepted {
                    removals: vec![a],
                    ..Default::default()
                },
            )?;
            assert!(applied.removed.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        // Case 6: photo added without a UUID before T0 and replaced at the same
        // (id, folder, filename) with a different rating during T0..T1 (both
        // UUIDs absent): the T0 fallback digest detects the replacement.
        {
            let mut f = fixture()?;
            let a = f.id("IMG_1001.dng");
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_checksums WHERE photo=?", [a.0])?;
            f.cat
                .db_for_tests()
                .execute("DELETE FROM photo_uuids WHERE photo=?", [a.0])?;
            std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
            let inputs = f.cat.sync_inputs(SyncScope::All)?;
            // Simulate replacement at the same row id with a different rating,
            // still without a UUID.
            f.cat.set_metadata_of(&[(a, 5, 0, String::new())])?;
            let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan.missing.len(), 1);
            let applied = f.apply(
                &plan,
                &Accepted {
                    removals: vec![a],
                    ..Default::default()
                },
            )?;
            assert!(applied.removed.is_empty());
            assert!(
                applied
                    .skipped
                    .iter()
                    .any(|s| s.reason == "changed in the catalog during the scan"),
                "{:?}",
                applied.skipped
            );
        }
        Ok(())
    }

    #[test]
    fn nameless_lightroom_keyword_does_not_trigger_keywords_badge() -> Result<()> {
        let f = fixture()?;
        let a = f.id("IMG_1001.dng");
        f.cat.db_for_tests().execute_batch(&format!(
            "INSERT INTO keywords(id, name, parent) VALUES (900, '', NULL);
             INSERT INTO photo_keywords(photo, keyword) VALUES ({}, 900);",
            a.0
        ))?;
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let plan = f.plan(SyncScope::Folder(f.folder("Lisbon")))?;
        let summary = plan.family_summary(a).expect("sealed summary");
        assert!(!summary.keywords, "nameless keyword must not set badge");
        Ok(())
    }

    #[test]
    fn concurrent_family_changes_during_scan_appear_in_family_summary() -> Result<()> {
        let mut f = fixture()?;
        let a = f.id("IMG_1001.dng");
        std::fs::remove_file(f.root.join("Lisbon/IMG_1001.dng"))?;
        let inputs = f.cat.sync_inputs(SyncScope::Folder(f.folder("Lisbon")))?;
        // External mutations during T0..T1: rating, keyword, note, collection, virtual copy, edit.
        f.cat.set_metadata_of(&[(a, 5, 0, String::new())])?;
        f.cat.add_keywords(&[a], &[vec!["Keep".into()]])?;
        f.cat.set_note(&[a], "Do not lose")?;
        let _ = f.cat.create_collection_of("Selects", None, &[a])?;
        let _ = f.cat.create_virtual_copy(a)?;
        f.cat.db_for_tests().execute(
            "UPDATE photos SET edited_at='2026-01-01 00:00:00' WHERE id=?",
            [a.0],
        )?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        let summary = plan.family_summary(a).expect("sealed summary");
        assert_eq!(summary.rating, 5);
        assert!(summary.edited);
        assert!(summary.keywords);
        assert!(summary.note);
        assert_eq!(summary.collections, 1);
        assert_eq!(summary.copies, 1);
        Ok(())
    }

    #[test]
    fn sync_reader_prepares_inputs_on_a_read_only_connection_and_respects_cancel() -> Result<()> {
        let f = fixture()?;
        let a = f.id("IMG_1001.dng");
        let to = f.root.join("Porto/IMG_1001.dng");
        std::fs::rename(f.root.join("Lisbon/IMG_1001.dng"), &to)?;
        let reader = f.cat.sync_reader();
        let stop = AtomicBool::new(true);
        let stopped = reader
            .sync_inputs(SyncScope::Folder(f.folder("Porto")), Cancel::new(&stop))
            .err()
            .expect("cancelled");
        assert!(stopped.is::<rawmakase_cancel::Cancelled>(), "{stopped:#}");
        let inputs = reader.sync_inputs(SyncScope::Folder(f.folder("Porto")), Cancel::NEVER)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan.moves.iter().map(|m| m.photo).collect::<Vec<_>>(), [a]);
        Ok(())
    }

    #[test]
    fn sidecars_pair_clear_split_refresh_digests_and_guard_races() -> Result<()> {
        let mut f = fixture()?;
        let a = f.id("IMG_1001.dng");
        let b = f.id("IMG_1002.dng");
        let lisbon = f.root.join("Lisbon");
        let scope = SyncScope::Folder(f.folder("Lisbon"));

        // 1. Newly dropped JPEG beside present RAW emits SidecarUpdate { added }
        // when treat_jpeg_separate = false, excluded from additions.
        let a_jpg = lisbon.join("IMG_1001.JPG");
        std::fs::write(&a_jpg, b"camera jpeg for 1001")?;
        let inputs = f.cat.sync_inputs_with(scope, false)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert!(plan.additions.is_empty(), "{:?}", plan.additions);
        assert_eq!(plan.sidecar_updates.len(), 1);
        assert_eq!(plan.sidecar_updates[0].photo, a);
        assert_eq!(plan.sidecar_updates[0].added, ["JPG"]);
        assert!(plan.sidecar_updates[0].removed.is_empty());
        let applied = f.cat.apply_folder_sync(
            &plan,
            &plan.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert_eq!(applied.sidecars_updated, 1);
        assert_eq!(f.cat.photos_of(&[a])?[0].sidecars, ["JPG"]);

        // 2. Non-photo sidecars (THM, WAV): present WAV stays untouched in
        // either mode (never split!), while missing THM emits SidecarUpdate { removed }.
        // Simultaneously, with treat_jpeg_separate = true, present JPG emits a
        // retroactive split Addition on the SAME master `a` — exercising the
        // Phase 1 SidecarUpdate -> Phase 2 split_from digest refresh!
        std::fs::write(lisbon.join("IMG_1001.WAV"), b"voice memo")?;
        f.cat.db_mut_for_tests().execute_batch(&format!(
            "INSERT INTO photo_sidecars(photo, extension) VALUES ({}, 'WAV'), ({}, 'THM');",
            a.0, a.0
        ))?;
        let inputs = f.cat.sync_inputs_with(scope, true)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan.sidecar_updates.len(), 1);
        assert_eq!(plan.sidecar_updates[0].photo, a);
        assert_eq!(plan.sidecar_updates[0].removed, ["THM"]);
        assert_eq!(plan.additions.len(), 1);
        assert_eq!(plan.additions[0].file, a_jpg);
        assert_eq!(plan.additions[0].split_from, Some((a, "JPG".into())));
        let applied = f.cat.apply_folder_sync(
            &plan,
            &plan.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
        assert_eq!(applied.sidecars_updated, 1);
        assert_eq!(applied.added, 1);
        assert_eq!(
            f.cat.photos_of(&[a])?[0].sidecars,
            ["WAV"],
            "THM removed in Phase 1, JPG detached in Phase 2, present WAV kept"
        );
        assert!(
            f.cat.photos()?.iter().any(|p| p.filename == "IMG_1001.JPG"),
            "split JPEG became an independent photo"
        );

        // 3. seal_acted T0..T1 sidecar mutation race leaves master unsealed.
        let b_jpg = lisbon.join("IMG_1002.JPG");
        std::fs::write(&b_jpg, b"camera jpeg for 1002")?;
        let inputs = f.cat.sync_inputs_with(scope, false)?;
        // External sidecar mutation during T0..T1:
        f.cat.db_mut_for_tests().execute(
            "INSERT INTO photo_sidecars(photo, extension) VALUES (?1, 'WAV')",
            [b.0],
        )?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan.sidecar_updates.len(), 1);
        assert!(
            plan.family_summary(b).is_none(),
            "master whose photo_sidecars changed in T0..T1 must not be sealed"
        );
        let applied = f.cat.apply_folder_sync(
            &plan,
            &plan.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert_eq!(applied.sidecars_updated, 0);
        assert_eq!(applied.skipped.len(), 1);
        // Clean up the synthetic WAV row.
        f.cat
            .db_mut_for_tests()
            .execute("DELETE FROM photo_sidecars WHERE photo=?1", [b.0])?;
        std::fs::remove_file(&b_jpg)?;

        // 4. SHA-256 matching runs BEFORE pairing: a missing catalog JPEG moved
        // and renamed to match present RAW `b`'s stem matches as a Move, NOT a
        // sidecar attachment.
        let c_jpg = f.root.join("Porto/OTHER.JPG");
        std::fs::write(&c_jpg, b"distinct-moved-jpeg-bytes-123456")?;
        f.cat.add_folder(&f.root.join("Porto"))?;
        f.checksum_all()?;
        let other_id = f.id("OTHER.JPG");
        std::fs::rename(&c_jpg, &b_jpg)?;
        let inputs = f.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(
            plan.moves
                .iter()
                .map(|m| (m.photo, m.to.clone()))
                .collect::<Vec<_>>(),
            [(other_id, b_jpg)],
            "missing JPEG matched by SHA-256 before RAW+JPEG pairing"
        );
        assert!(
            plan.sidecar_updates.is_empty(),
            "moved JPEG must not be hijacked as a sidecar of IMG_1002.dng: {:?}",
            plan.sidecar_updates
        );

        // 5. Find on Disk refuses a file already claimed by another master's
        // paired sidecar.
        let d_raw = f.root.join("Porto/PAIR.CR3");
        let d_jpg = f.root.join("Porto/PAIR.JPG");
        std::fs::write(&d_raw, b"raw pair bytes")?;
        std::fs::write(&d_jpg, b"paired jpeg bytes")?;
        f.cat.add_folder(&f.root.join("Porto"))?;
        let find_inputs = f.cat.find_inputs_with(other_id, &d_jpg, false)?;
        let err = crate::catalog::folder_sync::find_on_disk(
            &find_inputs,
            &|_| true,
            Cancel::NEVER,
            &|_| {},
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("already in the catalog"),
            "{err:#}"
        );
        Ok(())
    }

    #[test]
    fn folder_sync_dual_moves_duplicate_copies_and_differing_stem_case_sidecars() -> Result<()> {
        let mut f2 = fixture()?;
        let dir_a = f2.root.join("Lisbon");
        let dir_b = f2.root.join("Porto");

        // 1. Dual independent RAW + JPEG moved together: both verified moves
        // succeed in one sync without the RAW hijacking the JPEG as a sidecar.
        let separate = crate::catalog::NewPhotoDefaults::default().with_treat_jpeg_separate(true);
        let d_raw = dir_a.join("DUAL.CR3");
        let d_jpg = dir_a.join("DUAL.JPG");
        std::fs::write(&d_raw, bytes(41))?;
        std::fs::write(&d_jpg, bytes(42))?;
        f2.cat.import_folder(&dir_a, &separate, &[])?;
        f2.checksum_all()?;
        let id_raw = f2.id("DUAL.CR3");
        let id_jpg = f2.id("DUAL.JPG");

        std::fs::rename(&d_raw, dir_b.join("DUAL.CR3"))?;
        std::fs::rename(&d_jpg, dir_b.join("DUAL.JPG"))?;

        // Also place a duplicate copy of an existing JPEG next to a brand-new
        // RAW in Porto: Phase 2 must NOT hijack the copy JPEG onto the RAW.
        let orig_copy_jpg = dir_a.join("ORIG.JPG");
        std::fs::write(&orig_copy_jpg, bytes(43))?;
        f2.cat.import_folder(&dir_a, &separate, &[])?;
        f2.checksum_all()?;
        std::fs::write(dir_b.join("COPYPAIR.CR3"), bytes(44))?;
        std::fs::write(dir_b.join("COPYPAIR.JPG"), bytes(43))?;

        let inputs = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(
            plan.moves.len(),
            2,
            "both DUAL moves found: {:?}",
            plan.moves
        );
        let mut accepted = plan.default_accepted();
        // Accept both the new RAW and the duplicate-copy JPEG.
        accepted.additions = plan.additions.iter().map(|a| a.file.clone()).collect();
        let applied =
            f2.cat
                .apply_folder_sync(&plan, &accepted, &|_| true, None, &Default::default())?;
        assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
        assert_eq!(applied.moved.len(), 2);
        assert!(
            f2.cat.photos_of(&[id_raw])?[0].sidecars.is_empty(),
            "moved RAW must not hijack sibling moved JPEG"
        );
        assert_eq!(f2.cat.photos_of(&[id_jpg])?[0].path, dir_b.join("DUAL.JPG"));
        let copypair_raw = f2.id("COPYPAIR.CR3");
        assert!(
            f2.cat.photos_of(&[copypair_raw])?[0].sidecars.is_empty(),
            "new RAW must not hijack duplicate-copy JPEG"
        );
        assert!(
            f2.cat
                .photos()?
                .iter()
                .any(|p| p.filename == "COPYPAIR.JPG"),
            "accepted duplicate-copy JPEG must be imported as its own photo"
        );

        // 2. Differing stem case on disk (`stemcase.CR3` paired with `STEMCASE.JPG`):
        // sync must recognize the paired JPEG as present, not missing.
        std::fs::write(dir_a.join("stemcase.CR3"), b"stem-case-raw")?;
        std::fs::write(dir_a.join("STEMCASE.JPG"), b"stem-case-jpg")?;
        f2.cat.add_folder(&dir_a)?;
        let sc_raw = f2.id("stemcase.CR3");
        assert_eq!(f2.cat.photos_of(&[sc_raw])?[0].sidecars, ["JPG"]);
        let inputs = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert!(
            plan.sidecar_updates.is_empty(),
            "differing-stem-case paired sidecar must stay present: {:?}",
            plan.sidecar_updates
        );
        assert!(
            plan.additions.is_empty(),
            "differing-stem-case paired sidecar must not appear as unknown: {:?}",
            plan.additions
        );

        // 3. Paired RAW missing on disk while its paired JPEG remains:
        // Synchronize Folder attaches `split_from` so accepting default
        // additions detaches the JPEG from the missing RAW, imports it, keeps
        // Previous Import populated, and does not loop on a subsequent scan.
        let orphan_raw = dir_a.join("ORPHAN.CR3");
        let orphan_jpg = dir_a.join("ORPHAN.JPG");
        std::fs::write(&orphan_raw, bytes(51))?;
        std::fs::write(&orphan_jpg, bytes(52))?;
        f2.cat.add_folder(&dir_a)?;
        let orphan_id = f2.id("ORPHAN.CR3");
        assert_eq!(f2.cat.photos_of(&[orphan_id])?[0].sidecars, ["JPG"]);
        std::fs::remove_file(&orphan_raw)?;

        let inputs = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan.additions.len(), 1);
        assert_eq!(plan.additions[0].file, orphan_jpg);
        assert_eq!(
            plan.additions[0].split_from,
            Some((orphan_id, "JPG".to_string()))
        );
        let applied = f2.cat.apply_folder_sync(
            &plan,
            &plan.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
        assert_eq!(applied.added, 1);
        assert!(
            f2.cat.photos_of(&[orphan_id])?[0].sidecars.is_empty(),
            "missing RAW's JPG sidecar detached when orphaned JPEG imported"
        );
        let orphan_jpg_id = f2.id("ORPHAN.JPG");
        assert_eq!(f2.cat.previous_import()?, [orphan_jpg_id]);
        // Subsequent sync must not offer ORPHAN.JPG again.
        let inputs2 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan2 = scan(&inputs2, &|_| true, Cancel::NEVER, &|_| {})?;
        assert!(plan2.additions.is_empty(), "{:?}", plan2.additions);

        // Also when the user accepts BOTH removing the missing RAW and adding
        // the remaining JPEG in one sync: Phase 1 deletes the RAW and Phase 2
        // inserts the JPEG cleanly without failing the digest check.
        let both_raw = dir_a.join("BOTH.CR3");
        let both_jpg = dir_a.join("BOTH.JPG");
        std::fs::write(&both_raw, bytes(53))?;
        std::fs::write(&both_jpg, bytes(54))?;
        f2.cat.add_folder(&dir_a)?;
        let both_id = f2.id("BOTH.CR3");
        std::fs::remove_file(&both_raw)?;
        let inputs3 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan3 = scan(&inputs3, &|_| true, Cancel::NEVER, &|_| {})?;
        let mut accepted3 = plan3.default_accepted();
        accepted3.removals.push(both_id);
        let applied3 =
            f2.cat
                .apply_folder_sync(&plan3, &accepted3, &|_| true, None, &Default::default())?;
        assert!(applied3.skipped.is_empty(), "{:?}", applied3.skipped);
        assert_eq!(applied3.removed, [both_id]);
        assert_eq!(applied3.added, 1);
        assert!(f2.cat.photos()?.iter().any(|p| p.filename == "BOTH.JPG"));

        // 4. In-folder RAW rename (`REN_SRC.CR3` -> `REN_DST.CR3`) while
        // `REN_SRC.JPG` remains (and `REN_DST.JPG` also exists beside
        // `REN_DST.CR3`): Phase 1 moves `REN_SRC.CR3` -> `REN_DST.CR3` and
        // attaches `REN_DST.JPG`, and Phase 2 imports orphaned `REN_SRC.JPG`
        // without failing digest check or detaching `REN_DST.JPG`.
        let ren_src_raw = dir_a.join("REN_SRC.CR3");
        let ren_src_jpg = dir_a.join("REN_SRC.JPG");
        let ren_dst_raw = dir_a.join("REN_DST.CR3");
        let ren_dst_jpg = dir_a.join("REN_DST.JPG");
        std::fs::write(&ren_src_raw, bytes(55))?;
        std::fs::write(&ren_src_jpg, bytes(56))?;
        f2.cat.add_folder(&dir_a)?;
        f2.checksum_all()?;
        let ren_id = f2.id("REN_SRC.CR3");
        assert_eq!(f2.cat.photos_of(&[ren_id])?[0].sidecars, ["JPG"]);
        std::fs::rename(&ren_src_raw, &ren_dst_raw)?;
        std::fs::write(&ren_dst_jpg, bytes(57))?;

        let inputs4 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan4 = scan(&inputs4, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan4.moves.len(), 1);
        assert_eq!(plan4.moves[0].photo, ren_id);
        assert_eq!(plan4.moves[0].to, ren_dst_raw);
        assert_eq!(plan4.additions.len(), 1);
        assert_eq!(plan4.additions[0].file, ren_src_jpg);
        let applied4 = f2.cat.apply_folder_sync(
            &plan4,
            &plan4.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied4.skipped.is_empty(), "{:?}", applied4.skipped);
        assert_eq!(applied4.moved, [ren_id]);
        assert_eq!(applied4.added, 1);
        assert_eq!(
            f2.cat.photos_of(&[ren_id])?[0].sidecars,
            ["JPG"],
            "REN_DST.CR3 keeps its new paired REN_DST.JPG sidecar"
        );
        assert!(f2.cat.photos()?.iter().any(|p| p.filename == "REN_SRC.JPG"));

        // 5. Case-only in-folder RAW rename on case-sensitive volumes
        // (`CASEREN.CR3` -> `caseren.cr3` while `CASEREN.JPG` remains,
        // `treat_jpeg_separate = false`), even when another catalog photo in
        // `dir_b` has identical bytes to `CASEREN.JPG`: Rule 4 keeps
        // `CASEREN.JPG` paired onto the same master without offering a split.
        let cr_upper = dir_a.join("CASEREN.CR3");
        let cr_jpg = dir_a.join("CASEREN.JPG");
        let cr_lower = dir_a.join("caseren.cr3");
        let cr_dup_backup = dir_b.join("DUP_OF_CR.JPG");
        std::fs::write(&cr_upper, bytes(58))?;
        std::fs::write(&cr_jpg, bytes(59))?;
        std::fs::write(&cr_dup_backup, bytes(59))?;
        f2.cat.add_folder(&dir_a)?;
        f2.cat.add_folder(&dir_b)?;
        f2.checksum_all()?;
        let cr_id = f2.id("CASEREN.CR3");
        assert_eq!(f2.cat.photos_of(&[cr_id])?[0].sidecars, ["JPG"]);
        // Test case-only rename only on case-sensitive volumes.
        let probe_a = dir_a.join("CASEPROBE_A.tmp");
        let probe_b = dir_a.join("caseprobe_a.tmp");
        std::fs::write(&probe_a, b"a")?;
        let is_case_sensitive = !probe_b.exists();
        std::fs::remove_file(&probe_a)?;
        if is_case_sensitive {
            std::fs::rename(&cr_upper, &cr_lower)?;
            let inputs5 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
            let plan5 = scan(&inputs5, &|_| true, Cancel::NEVER, &|_| {})?;
            assert_eq!(plan5.moves.len(), 1);
            assert_eq!(plan5.moves[0].photo, cr_id);
            assert_eq!(plan5.moves[0].to, cr_lower);
            assert!(
                plan5.additions.is_empty(),
                "CASEREN.JPG must stay paired with its own moved master even with a byte-identical copy elsewhere: {:?}",
                plan5.additions
            );
            let applied5 = f2.cat.apply_folder_sync(
                &plan5,
                &plan5.default_accepted(),
                &|_| true,
                None,
                &Default::default(),
            )?;
            assert!(applied5.skipped.is_empty(), "{:?}", applied5.skipped);
            assert_eq!(applied5.moved, [cr_id]);
            assert_eq!(f2.cat.photos_of(&[cr_id])?[0].filename, "caseren.cr3");
            assert_eq!(f2.cat.photos_of(&[cr_id])?[0].sidecars, ["JPG"]);
        }

        // 6. Orphaned `split_from` JPEG must not be hijacked by an unrelated
        // moved RAW that takes over the same stem in the same sync.
        let orig_a_raw = dir_a.join("SWAP_A.CR3");
        let orig_a_jpg = dir_a.join("SWAP_A.JPG");
        let other_b_raw = dir_a.join("SWAP_B.DNG");
        std::fs::write(&orig_a_raw, bytes(60))?;
        std::fs::write(&orig_a_jpg, bytes(61))?;
        std::fs::write(&other_b_raw, bytes(62))?;
        f2.cat.add_folder(&dir_a)?;
        f2.checksum_all()?;
        let id_a = f2.id("SWAP_A.CR3");
        let id_b = f2.id("SWAP_B.DNG");
        assert_eq!(f2.cat.photos_of(&[id_a])?[0].sidecars, ["JPG"]);

        std::fs::rename(&orig_a_raw, dir_a.join("SWAP_A_RENAMED.CR3"))?;
        std::fs::rename(&other_b_raw, dir_a.join("SWAP_A.DNG"))?;
        let inputs6 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan6 = scan(&inputs6, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan6.moves.len(), 2);
        assert_eq!(plan6.additions.len(), 1);
        assert_eq!(plan6.additions[0].file, orig_a_jpg);
        assert_eq!(plan6.additions[0].split_from, Some((id_a, "JPG".into())));
        let applied6 = f2.cat.apply_folder_sync(
            &plan6,
            &plan6.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied6.skipped.is_empty(), "{:?}", applied6.skipped);
        assert_eq!(applied6.moved.len(), 2);
        assert_eq!(applied6.added, 1);
        assert!(
            f2.cat.photos_of(&[id_b])?[0].sidecars.is_empty(),
            "unrelated moved RAW must not hijack SWAP_A.JPG"
        );
        assert!(f2.cat.photos()?.iter().any(|p| p.filename == "SWAP_A.JPG"));

        // 7. Non-RAW master (JPEG) preserves its recorded non-JPEG companion
        // (`WAV`) across a Move.
        let nonraw_jpg = dir_a.join("VOICE.JPG");
        let nonraw_wav = dir_a.join("VOICE.WAV");
        std::fs::write(&nonraw_jpg, bytes(63))?;
        std::fs::write(&nonraw_wav, b"voice-memo")?;
        f2.cat.import_folder(&dir_a, &separate, &[])?;
        f2.checksum_all()?;
        let voice_id = f2.id("VOICE.JPG");
        f2.cat.db_mut_for_tests().execute(
            "INSERT INTO photo_sidecars(photo, extension) VALUES (?1, 'WAV')",
            [voice_id.0],
        )?;
        std::fs::rename(&nonraw_jpg, dir_b.join("VOICE.JPG"))?;
        std::fs::rename(&nonraw_wav, dir_b.join("VOICE.WAV"))?;
        let inputs7 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan7 = scan(&inputs7, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan7.moves.len(), 1);
        let applied7 = f2.cat.apply_folder_sync(
            &plan7,
            &plan7.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied7.skipped.is_empty(), "{:?}", applied7.skipped);
        assert_eq!(
            f2.cat.photos_of(&[voice_id])?[0].sidecars,
            ["WAV"],
            "non-RAW master keeps present non-JPEG WAV companion across Move"
        );

        // 7b. Lightroom-imported non-RAW TIFF master keeps its recorded `JPG`
        // sidecar across a Move when `!treat_jpeg_separate`, and drops it when
        // `treat_jpeg_separate` is enabled.
        let tif_master = dir_a.join("SCAN.TIF");
        let tif_jpg = dir_a.join("SCAN.JPG");
        std::fs::write(&tif_master, bytes(67))?;
        std::fs::write(&tif_jpg, bytes(68))?;
        f2.cat.import_folder(&dir_a, &separate, &[])?;
        f2.checksum_all()?;
        let tif_id = f2.id("SCAN.TIF");
        let tif_jpg_id = f2.id("SCAN.JPG");
        // Model Lightroom import state: SCAN.TIF owns SCAN.JPG as a recorded
        // sidecar instead of an independent photo row.
        f2.cat
            .db_mut_for_tests()
            .execute("DELETE FROM photos WHERE id=?1", [tif_jpg_id.0])?;
        f2.cat.db_mut_for_tests().execute(
            "INSERT INTO photo_sidecars(photo, extension) VALUES (?1, 'JPG')",
            [tif_id.0],
        )?;
        std::fs::rename(&tif_master, dir_b.join("SCAN.TIF"))?;
        std::fs::rename(&tif_jpg, dir_b.join("SCAN.JPG"))?;
        let inputs7b = f2.cat.sync_inputs_with(SyncScope::All, false)?;
        let plan7b = scan(&inputs7b, &|_| true, Cancel::NEVER, &|_| {})?;
        assert_eq!(plan7b.moves.len(), 1);
        let applied7b = f2.cat.apply_folder_sync(
            &plan7b,
            &plan7b.default_accepted(),
            &|_| true,
            None,
            &Default::default(),
        )?;
        assert!(applied7b.skipped.is_empty(), "{:?}", applied7b.skipped);
        assert_eq!(
            f2.cat.photos_of(&[tif_id])?[0].sidecars,
            ["JPG"],
            "non-RAW TIFF master keeps recorded JPG sidecar across Move when pairing is active"
        );

        // 8. On case-sensitive volumes, a distinct case-variant JPEG (`CASEVIS.jpg`)
        // dropped beside paired `CASEVIS.CR3` + `CASEVIS.JPG` is not hidden by
        // `known_sidecars`.
        if is_case_sensitive {
            let cv_raw = dir_a.join("CASEVIS.CR3");
            let cv_upper = dir_a.join("CASEVIS.JPG");
            let cv_lower = dir_a.join("CASEVIS.jpg");
            std::fs::write(&cv_raw, bytes(64))?;
            std::fs::write(&cv_upper, bytes(65))?;
            f2.cat.add_folder(&dir_a)?;
            std::fs::write(&cv_lower, bytes(66))?;
            let inputs8 = f2.cat.sync_inputs_with(SyncScope::All, false)?;
            let plan8 = scan(&inputs8, &|_| true, Cancel::NEVER, &|_| {})?;
            assert!(
                plan8.additions.iter().any(|a| a.file == cv_lower),
                "distinct CASEVIS.jpg must not be hidden by paired CASEVIS.JPG: {:?}",
                plan8.additions
            );
            let applied8 = f2.cat.apply_folder_sync(
                &plan8,
                &plan8.default_accepted(),
                &|_| true,
                None,
                &Default::default(),
            )?;
            assert_eq!(applied8.added, 0);
            assert!(
                applied8
                    .skipped
                    .iter()
                    .any(|s| s.path == cv_lower && s.reason.contains("paired sidecar")),
                "case-variant conflict must be reported in skipped rather than silently dropped: {:?}",
                applied8.skipped
            );
        }
        Ok(())
    }
}

#[test]
fn a_user_state_digest_is_what_releases_before_photo_uuids_journalled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.db_for_tests().execute_batch(
        "INSERT INTO roots(id, original_path) VALUES (1, '/photos/');
         INSERT INTO folders(id, root, relative_path) VALUES (1, 1, '');
         INSERT INTO photos(id, folder, filename, original_path, rating)
             VALUES (1, 1, 'a.ARW', '/photos/a.ARW', 3);
         INSERT INTO photos(id, folder, filename, original_path, master_id, copy_name)
             VALUES (2, 1, 'a.ARW', '/photos/a.ARW', 1, 'Copy 1');",
    )?;
    // What 0.7.2 computes for this family and keeps in a file operation's
    // journal: recovery compares it with the digest this release computes.
    let journalled = "f93b9a1d76de78323eb32a1eb3bafc98ec3c685a3a55465f3012dbc9341a5f67";
    let hex = |cat: &Catalog| -> Result<String> {
        let digest = user_state(&cat.db, crate::catalog::PhotoId(1))?.unwrap();
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    };
    assert_eq!(hex(&cat)?, journalled, "without UUIDs yet");
    cat.db_for_tests().execute_batch(
        "INSERT INTO photo_uuids(photo, uuid) VALUES
             (1, '3f2504e0-4f89-41d3-9a0c-0305e82c3301'),
             (2, '3f2504e0-4f89-41d3-9a0c-0305e82c3302');",
    )?;
    assert_eq!(hex(&cat)?, journalled, "once an open gave them theirs");
    // Faces found in the background are no part of what the user made of it.
    cat.db_for_tests().execute_batch(
        "INSERT INTO face_scans(photo, model, identity) VALUES (1, 'm', '{}');
         INSERT INTO faces(photo, model, x, y, w, h, score, pixels, landmarks, embedding,
             state) VALUES (1, 'm', 0, 0, 1, 1, 1, 100, x'', x'', 'unnamed');",
    )?;
    assert_eq!(hex(&cat)?, journalled, "with faces found");
    Ok(())
}
