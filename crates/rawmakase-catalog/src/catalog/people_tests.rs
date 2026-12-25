//! Faces found in photos, the people they are, and what the catalog's other
//! operations do with them.
use super::*;
use crate::storage::Identity;
use anyhow::Context as _;
use std::collections::{BTreeMap, BTreeSet};

const MODEL: &str = "yunet-2023mar-sface-2021dec-v1";

/// A catalog of photos a.arw to d.arw in folder `photos`.
fn catalog() -> Result<(tempfile::TempDir, Catalog, Vec<PhotoId>)> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.arw", "b.arw", "c.arw", "d.arw"] {
        std::fs::write(folder.join(name), name.as_bytes())?;
    }
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    cat.set_finds_people(true)?;
    let ids = cat.photos()?.iter().map(|p| p.id).collect();
    Ok((dir, cat, ids))
}

fn identity(n: u64) -> Identity {
    Identity {
        size: 1000 + n,
        modified_ns: 1_700_000_000_000_000_000,
        prefix_hash: format!("{n:016x}"),
    }
}

/// A face at `x` (fraction of the width), 0.2 wide, with vector `v`.
fn face(x: f32, v: f32) -> FoundFace {
    FoundFace {
        bbox: [x, 0.3, 0.2, 0.25],
        score: 0.9,
        pixels: 120.0,
        landmarks: [
            [x + 0.05, 0.35],
            [x + 0.15, 0.35],
            [x + 0.1, 0.4],
            [x + 0.06, 0.5],
            [x + 0.14, 0.5],
        ],
        embedding: vec![v, 1.0 - v, 0.5],
    }
}

fn scan(photo: PhotoId, n: u64, faces: Vec<FoundFace>) -> FaceScan {
    FaceScan {
        photo,
        model: MODEL.into(),
        identity: identity(n),
        size: (800, 600),
        orientation: Some(1),
        faces,
    }
}

fn keywords_of(cat: &Catalog, photo: PhotoId) -> Result<Vec<String>> {
    let labels = keyword_labels(&cat.keyword_list()?);
    let ids: Vec<i64> = cat
        .db_for_tests()
        .prepare("SELECT keyword FROM photo_keywords WHERE photo=? ORDER BY keyword")?
        .query_map([photo.0], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(labels_of(&ids, &labels))
}

fn count(cat: &Catalog, sql: &str) -> Result<i64> {
    Ok(cat.db_for_tests().query_row(sql, [], |r| r.get(0))?)
}

/// Offering the faces of an import for naming is off until turned on, kept in the
/// catalog, and outlasts deleting all face data, as a preference does.
#[test]
fn naming_people_after_an_import_is_a_setting_of_the_catalog() -> Result<()> {
    let (dir, mut cat, _) = catalog()?;
    assert!(!cat.names_people_after_import()?);
    cat.set_names_people_after_import(true)?;
    drop(cat);
    let mut cat = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    assert!(cat.names_people_after_import()?);
    cat.delete_face_data()?;
    assert!(cat.names_people_after_import()?);
    cat.set_names_people_after_import(false)?;
    assert!(!cat.names_people_after_import()?);
    Ok(())
}

#[test]
fn a_scan_keeps_its_faces_with_the_master_and_the_file_it_read() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    assert!(cat.face_scans(MODEL)?.is_empty());
    let copy = cat.create_virtual_copy(ids[0])?;
    // Found through a virtual copy, kept with its master.
    let saved = cat.save_face_scans(&[
        scan(copy, 1, vec![face(0.1, 0.2), face(0.6, 0.8)]),
        scan(ids[1], 2, vec![]),
    ])?;
    assert_eq!(saved.added.len(), 2);
    assert!(saved.removed.is_empty());
    let scans = cat.face_scans(MODEL)?;
    assert_eq!(
        scans,
        [(ids[0], identity(1)), (ids[1], identity(2))]
            .into_iter()
            .collect()
    );
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces.len(), 2);
    assert!(
        faces
            .iter()
            .all(|f| f.photo == ids[0] && f.state == FaceState::Unnamed)
    );
    // Everything round-trips: the box, landmarks and vector as the scan gave them.
    let first = &faces[0];
    let found = face(0.1, 0.2);
    assert_eq!(
        (first.bbox, first.landmarks, &first.embedding, first.pixels),
        (found.bbox, found.landmarks, &found.embedding, found.pixels)
    );
    assert_eq!(
        cat.faces_with_ids(&[saved.added[1], FaceId(999)])?,
        faces[1..]
    );
    let shown = cat.faces_shown(MODEL)?;
    assert!(shown.iter().all(|f| f.embedding.is_empty()));
    assert_eq!(shown[0].bbox, faces[0].bbox);
    // The preview's size each scan read, to place the faces only on a photo shown in
    // the same frame.
    assert_eq!(cat.face_scan_sizes(MODEL)?[&ids[0]], (800, 600));
    // The copy's faces are its master's; other models' faces are apart.
    assert_eq!(cat.faces_in(copy)?, faces);
    assert!(cat.faces("another-model")?.is_empty());
    Ok(())
}

#[test]
fn a_scan_of_a_photo_gone_or_a_file_already_scanned_changes_nothing() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let before = cat.faces(MODEL)?;
    // The same file again (another window, a queued read): nothing changes.
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.5, 0.5), face(0.7, 0.1)])])?;
    assert_eq!(saved, SavedScans::default());
    assert_eq!(cat.faces(MODEL)?, before);
    // A photo removed meanwhile keeps nothing, and its faces went with it, also when
    // a release without people removes it.
    cat.db_mut_for_tests()
        .execute("DELETE FROM photos WHERE id=?", [ids[0].0])?;
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 0);
    assert_eq!(count(&cat, "SELECT count(*) FROM face_scans")?, 0);
    let saved = cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.1, 0.2)])])?;
    assert_eq!(saved, SavedScans::default());
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 0);
    Ok(())
}

#[test]
fn a_changed_file_is_scanned_again_and_named_faces_keep_their_names() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.6, 0.8)])])?;
    let (ann_face, other) = (saved.added[0], saved.added[1]);
    let ann = cat.person_named("Ann")?;
    let bob = cat.person_named("Bob")?;
    cat.confirm_faces(&[ann_face], ann)?;
    cat.reject_faces(&[other], bob)?;
    cat.set_person_cover(ann, Some(ann_face))?;
    // Edited elsewhere: the file changed, its faces found a little moved, and a third.
    let again = cat.save_face_scans(&[scan(
        ids[0],
        2,
        vec![face(0.12, 0.2), face(0.62, 0.8), face(0.35, 0.4)],
    )])?;
    assert_eq!(again.removed, vec![ann_face, other]);
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces.len(), 3);
    let at = |x: f32| faces.iter().find(|f| f.bbox[0] == x).context("face");
    assert_eq!(
        (at(0.12)?.person, at(0.12)?.state),
        (Some(ann), FaceState::Confirmed)
    );
    assert_eq!(at(0.35)?.state, FaceState::Unnamed);
    assert_eq!(cat.face_rejections()?, vec![(at(0.62)?.id, bob)]);
    let people = cat.people(MODEL)?;
    assert_eq!(people[0].cover, Some(at(0.12)?.id));
    // New faces never take an old one's id.
    assert!(faces.iter().all(|f| f.id > other));
    // Ann's keyword stays on the photo, as her face is still hers.
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

#[test]
fn naming_faces_gives_their_photos_the_persons_keyword_under_people() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2), face(0.6, 0.8)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let [a1, a2, b1] = saved.added[..] else {
        panic!("three faces")
    };
    let ann = cat.person_named("Ann")?;
    // The same name, in any case, is the same person.
    assert_eq!(cat.person_named(" ann ")?, ann);
    cat.confirm_faces(&[a1, a2, b1], ann)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    assert_eq!(keywords_of(&cat, ids[1])?, ["Ann < People"]);
    let people = cat.people(MODEL)?;
    assert_eq!(people.len(), 1);
    assert_eq!(
        (people[0].name.as_str(), people[0].faces, people[0].photos),
        ("Ann", 3, 2)
    );
    // One of the photo's two faces unnamed: it keeps the keyword; both, it loses it.
    cat.unname_faces(&[a2])?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    cat.reject_faces(&[a1], ann)?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    assert_eq!(cat.face_rejections()?, vec![(a1, ann)]);
    // Named again, it is no longer rejected.
    cat.confirm_faces(&[a1], ann)?;
    assert!(cat.face_rejections()?.is_empty());
    // A face confirmed as someone else changes keyword.
    let bob = cat.person_named("Bob")?;
    cat.confirm_faces(&[a1], bob)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Bob < People"]);
    // A name that is a keyword under People already is that keyword.
    cat.add_keywords(&[ids[3]], &[vec!["People".into(), "Carla".into()]])?;
    let carla = cat.person_named("Carla")?;
    cat.confirm_faces(&[a2], carla)?;
    assert!(keywords_of(&cat, ids[0])?.contains(&"Carla < People".to_string()));
    let carlas = cat
        .keyword_list()?
        .iter()
        .filter(|k| k.name == "Carla")
        .count();
    assert_eq!(carlas, 1);
    Ok(())
}

#[test]
fn grouping_never_overrides_a_name_or_a_rejection() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(
        ids[0],
        1,
        vec![
            face(0.0, 0.1),
            face(0.25, 0.2),
            face(0.5, 0.3),
            face(0.75, 0.4),
        ],
    )])?;
    let [f1, f2, f3, f4] = saved.added[..] else {
        panic!("four faces")
    };
    let ann = cat.person_named("Ann")?;
    let bob = cat.person_named("Bob")?;
    // Worked out from the faces before these changes landed.
    let groups = BTreeMap::from([(f1, 7), (f2, 7), (f3, 7), (f4, 8)]);
    let suggestions = BTreeMap::from([(f1, ann), (f2, ann), (f3, bob)]);
    cat.confirm_faces(&[f1], bob)?;
    cat.reject_faces(&[f2], ann)?;
    let all: BTreeSet<FaceId> = saved.added.iter().copied().collect();
    cat.save_face_grouping(MODEL, &all, &groups, &suggestions)?;
    let state = |cat: &Catalog, id: FaceId| -> Result<(Option<PersonId>, FaceState, Option<i64>)> {
        let f = cat
            .faces(MODEL)?
            .into_iter()
            .find(|f| f.id == id)
            .context("face")?;
        Ok((f.person, f.state, f.cluster))
    };
    assert_eq!(state(&cat, f1)?, (Some(bob), FaceState::Confirmed, None));
    // Rejected for Ann: neither suggested nor grouped, as the write was refused whole.
    assert_eq!(state(&cat, f2)?, (None, FaceState::Unnamed, None));
    assert_eq!(state(&cat, f3)?, (Some(bob), FaceState::Suggested, Some(7)));
    assert_eq!(state(&cat, f4)?, (None, FaceState::Unnamed, Some(8)));
    // A suggestion keeps no keyword; the next grouping clears what it no longer says.
    assert_eq!(keywords_of(&cat, ids[0])?, ["Bob < People"]);
    // Only the faces grouping knows: f4, never read, keeps its group.
    let some: BTreeSet<FaceId> = [f1, f2, f3].into();
    cat.save_face_grouping(MODEL, &some, &BTreeMap::new(), &BTreeMap::new())?;
    assert_eq!(state(&cat, f3)?, (None, FaceState::Unnamed, None));
    assert_eq!(state(&cat, f1)?, (Some(bob), FaceState::Confirmed, None));
    assert_eq!(state(&cat, f4)?, (None, FaceState::Unnamed, Some(8)));
    Ok(())
}

/// Grouping's answer is written only while finding people is on, as the catalog says
/// when it is written: another window may have turned it off.
#[test]
fn grouping_writes_nothing_once_finding_people_is_off() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let known: BTreeSet<FaceId> = saved.added.iter().copied().collect();
    let groups: BTreeMap<FaceId, i64> = [(saved.added[0], 7)].into();
    Catalog::open(dir.path().join("Photos.rawmakase"))?.set_finds_people(false)?;
    assert!(!cat.save_face_grouping(MODEL, &known, &groups, &BTreeMap::new())?);
    assert_eq!(cat.faces(MODEL)?[0].cluster, None);
    cat.set_finds_people(true)?;
    assert!(cat.save_face_grouping(MODEL, &known, &groups, &BTreeMap::new())?);
    assert_eq!(cat.faces(MODEL)?[0].cluster, Some(7));
    Ok(())
}

#[test]
fn people_merge_rename_through_their_keyword_and_go() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2), face(0.5, 0.5)]),
    ])?;
    let ann = cat.person_named("Ann")?;
    let annie = cat.person_named("Annie")?;
    cat.confirm_faces(&[saved.added[0]], ann)?;
    cat.confirm_faces(&[saved.added[1]], annie)?;
    cat.reject_faces(&[saved.added[2]], annie)?;
    // Renaming is the keyword's: the Keyword List and the person agree.
    let keyword = cat
        .people(MODEL)?
        .iter()
        .find(|p| p.id == ann)
        .context("Ann")?
        .keyword;
    cat.rename_keyword(keyword, "Anna")?;
    assert!(cat.people(MODEL)?.iter().any(|p| p.name == "Anna"));
    // Annie is Anna: her faces, photos and rejections become Anna's.
    cat.merge_people(annie, ann)?;
    let people = cat.people(MODEL)?;
    assert_eq!(people.len(), 1);
    assert_eq!((people[0].faces, people[0].photos), (2, 2));
    assert_eq!(keywords_of(&cat, ids[1])?, ["Anna < People"]);
    assert_eq!(cat.face_rejections()?, vec![(saved.added[2], ann)]);
    assert!(cat.merge_people(ann, ann).is_err());
    assert!(cat.confirm_faces(&[saved.added[2]], annie).is_err());
    // A person whose keyword is deleted is gone with it, and back with an Undo.
    let change = cat.delete_keywords(&[keyword])?;
    assert!(cat.people(MODEL)?.is_empty());
    cat.restore_keywords(&change.before)?;
    assert_eq!(cat.people(MODEL)?.len(), 1);
    // Deleted, their faces are nobody's; the keyword stays.
    cat.delete_person(ann)?;
    assert!(cat.people(MODEL)?.is_empty());
    assert!(cat.faces(MODEL)?.iter().all(|f| f.person.is_none()));
    assert!(cat.face_rejections()?.is_empty());
    assert_eq!(keywords_of(&cat, ids[1])?, ["Anna < People"]);
    // A person made since never takes a deleted one's id.
    assert!(cat.person_named("Dora")?.0 > annie.0);
    Ok(())
}

#[test]
fn deleting_face_data_leaves_the_keywords() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    let ann = cat.person_named("Ann")?;
    cat.confirm_faces(&[saved.added[0]], ann)?;
    cat.reject_faces(&[saved.added[1]], ann)?;
    cat.set_finds_people(true)?;
    cat.delete_face_data()?;
    // Turned off in the same transaction: nothing deleted while finding people stays on.
    assert!(!cat.finds_people()?);
    for table in ["faces", "face_scans", "face_rejections", "people"] {
        assert_eq!(
            count(&cat, &format!("SELECT count(*) FROM {table}"))?,
            0,
            "{table}"
        );
    }
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    assert!(cat.face_scans(MODEL)?.is_empty());
    Ok(())
}

/// A People Undo step taken before all face data was deleted, in another window say,
/// puts nothing back: the person removed stays gone. Turning finding people off alone
/// keeps it.
#[test]
fn undo_from_before_face_data_was_deleted_is_refused() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let removed = cat.delete_person(ann)?;
    cat.set_finds_people(false)?;
    cat.set_finds_people(true)?;
    cat.restore_people(&removed.before)?;
    assert_eq!(cat.people(MODEL)?.len(), 1);
    cat.restore_people(&removed.after)?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.delete_face_data()?;
    let refused = cat.restore_people(&removed.before).unwrap_err();
    assert!(refused.is::<FaceDataDeleted>(), "{refused:#}");
    assert!(cat.people(MODEL)?.is_empty());
    assert_eq!(count(&cat, "SELECT count(*) FROM people")?, 0);
    Ok(())
}

#[test]
fn set_copy_as_master_takes_the_faces_over() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let copy = cat.create_virtual_copy(ids[0])?;
    cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    cat.set_copy_as_master(copy)?;
    assert_eq!(cat.faces(MODEL)?[0].photo, copy);
    assert_eq!(cat.face_scans(MODEL)?.keys().collect::<Vec<_>>(), [&copy]);
    Ok(())
}

#[test]
fn export_as_catalog_keeps_the_faces_and_people_of_the_photos_it_exports() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let ann = cat.person_named("Ann")?;
    let bob = cat.person_named("Bob")?;
    cat.confirm_faces(&[saved.added[0]], ann)?;
    cat.confirm_faces(&[saved.added[1]], bob)?;
    let destination = dir.path().join("Export.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![ids[0]]), &destination)?;
    let exported = Catalog::open(destination.as_path())?;
    let faces = exported.faces(MODEL)?;
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].photo, ids[0]);
    let people = exported.people(MODEL)?;
    assert_eq!(
        people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Ann"]
    );
    assert_eq!(exported.face_scans(MODEL)?.len(), 1);
    Ok(())
}

/// A face kept that was said not to be someone keeps that person, and their keyword,
/// even when none of their own faces is kept: imported into a catalog that knows
/// them, the face is still never suggested for them.
#[test]
fn export_as_catalog_keeps_the_people_a_kept_face_is_not() -> Result<()> {
    let main_dir = tempfile::tempdir()?;
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let ann = cat.person_named("Ann")?;
    cat.confirm_faces(&[saved.added[1]], ann)?;
    cat.reject_faces(&[saved.added[0]], ann)?;
    let destination = dir.path().join("Export.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![ids[0]]), &destination)?;
    let exported = Catalog::open(destination.as_path())?;
    let people = exported.people(MODEL)?;
    let kept = people
        .iter()
        .find(|p| p.name == "Ann")
        .context("Ann kept")?;
    assert_eq!(exported.face_rejections()?, vec![(saved.added[0], kept.id)]);
    drop(exported);
    // Into a catalog that knows Ann: the face is still not her.
    let folder = main_dir.path().join("home");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("h.arw"), b"home")?;
    let mut main = Catalog::create(&main_dir.path().join("Main.rawmakase"))?;
    main.add_folder(&folder)?;
    main.set_finds_people(true)?;
    let ann_here = main.person_named("Ann")?;
    main.import_catalog(&destination, || true)?
        .context("began")?;
    let rejections = main.face_rejections()?;
    assert_eq!(rejections.len(), 1, "{rejections:?}");
    assert_eq!(rejections[0].1, ann_here);
    Ok(())
}

/// A face confirmed as someone keeps them in Export as Catalog's copy even when their
/// keyword was taken off every photo exported by hand: the keyword is theirs, not
/// unused, and the face stays theirs as it does in the catalog exported from.
#[test]
fn export_as_catalog_keeps_a_person_whose_keyword_no_photo_has() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat
        .keywords(ids[0])?
        .into_iter()
        .find(|k| k.path.last().is_some_and(|n| n == "Ann"))
        .context("Ann's keyword")?;
    cat.remove_keyword(&[ids[0]], keyword.id)?;
    assert!(cat.keywords(ids[0])?.is_empty());
    let destination = dir.path().join("Export.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![ids[0]]), &destination)?;
    let exported = Catalog::open(destination.as_path())?;
    let people = exported.people(MODEL)?;
    let kept = people
        .iter()
        .find(|p| p.name == "Ann")
        .context("Ann kept")?;
    assert_eq!(kept.id, ann);
    let faces = exported.faces(MODEL)?;
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].state, FaceState::Confirmed);
    assert_eq!(faces[0].person, Some(ann));
    Ok(())
}

/// Someone only suggested for a face of the photos exported, and confirmed on none
/// of them, is not taken into Export as Catalog's copy: neither their keyword, nor
/// they, nor the suggestion.
#[test]
fn export_as_catalog_leaves_out_a_person_only_suggested_there() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let theirs = cat.save_face_scans(&[scan(ids[1], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&theirs.added, "Ann")?;
    let here = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.3, 0.4)])])?;
    let known: BTreeSet<FaceId> = cat.faces(MODEL)?.into_iter().map(|f| f.id).collect();
    let groups = BTreeMap::from([(here.added[0], 1)]);
    let suggestions = BTreeMap::from([(here.added[0], ann)]);
    assert!(cat.save_face_grouping(MODEL, &known, &groups, &suggestions)?);
    let destination = dir.path().join("Export.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![ids[0]]), &destination)?;
    let exported = Catalog::open(destination.as_path())?;
    assert!(exported.people(MODEL)?.iter().all(|p| p.name != "Ann"));
    let faces = exported.faces(MODEL)?;
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].person, None);
    assert_eq!(faces[0].state, FaceState::Unnamed);
    assert!(exported.keyword_tree()?.iter().all(|k| k.name != "Ann"));
    Ok(())
}

/// A person's keyword Export as Catalog leaves out is no person's keyword there: a
/// keyword made there later, which may take its id in a catalog whose keyword ids
/// were never counted (all imported from Lightroom), is not left out of exports.
#[test]
fn export_as_catalog_forgets_the_person_keywords_it_leaves_out() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[1], 1, vec![face(0.1, 0.2)])])?;
    cat.name_faces(&saved.added, "Bob")?;
    cat.db_for_tests()
        .execute("DELETE FROM catalog_counters WHERE name='keyword_id'", [])?;
    let destination = dir.path().join("Export.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![ids[0]]), &destination)?;
    let mut exported = Catalog::open(destination.as_path())?;
    // Made as People and Bob were, one after another.
    exported.add_keywords(&[ids[0]], &[vec!["Beach".into()], vec!["Sunset".into()]])?;
    let marked = exported.person_keywords()?;
    for keyword in exported.keywords(ids[0])? {
        assert!(!marked.contains(&keyword.id), "{:?}", keyword.path);
    }
    Ok(())
}

#[test]
fn import_from_another_catalog_brings_faces_and_finds_people_by_keyword() -> Result<()> {
    let main_dir = tempfile::tempdir()?;
    let (trip_dir, mut trip, trip_ids) = catalog()?;
    // The main catalog has Ann already, with a face of her own.
    let folder = main_dir.path().join("home");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("h.arw"), b"home")?;
    let mut main = Catalog::create(&main_dir.path().join("Main.rawmakase"))?;
    main.add_folder(&folder)?;
    main.set_finds_people(true)?;
    let home = main.photos()?[0].id;
    let mine = main.save_face_scans(&[scan(home, 1, vec![face(0.1, 0.2), face(0.4, 0.4)])])?;
    let ann_here = main.person_named("Ann")?;
    main.confirm_faces(&[mine.added[0]], ann_here)?;
    let gone = main.person_named("Gone")?;
    main.delete_person(gone)?;

    let saved = trip.save_face_scans(&[scan(
        trip_ids[0],
        5,
        vec![face(0.1, 0.2), face(0.5, 0.5), face(0.8, 0.9)],
    )])?;
    let ann = trip.person_named("Ann")?;
    let eve = trip.person_named("Eve")?;
    trip.confirm_faces(&[saved.added[0]], ann)?;
    trip.confirm_faces(&[saved.added[1]], eve)?;
    trip.reject_faces(&[saved.added[2]], ann)?;
    // Eve's cover is a face that is gone.
    trip.set_person_cover(eve, Some(FaceId(9_999)))?;
    drop(trip);

    let report = main
        .import_catalog(&trip_dir.path().join("Photos.rawmakase"), || true)?
        .context("began")?;
    assert_eq!(report.added, 4);
    let people = main.people(MODEL)?;
    let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Ann", "Eve"]);
    // Ann is the main catalog's Ann, with her face from the trip.
    let ann_main = people.iter().find(|p| p.name == "Ann").context("Ann")?;
    assert_eq!(
        (ann_main.id, ann_main.faces, ann_main.photos),
        (ann_here, 2, 2)
    );
    // Every face came, above every face id given here, and the trip's scan with it.
    let faces = main.faces(MODEL)?;
    assert_eq!(faces.len(), 5);
    let added: Vec<&StoredFace> = faces.iter().filter(|f| f.photo != home).collect();
    assert!(added.iter().all(|f| f.id > mine.added[1]));
    assert_eq!(main.face_scans(MODEL)?.len(), 2);
    let rejected = added.iter().find(|f| f.bbox[0] == 0.8).context("face")?;
    assert_eq!(main.face_rejections()?, vec![(rejected.id, ann_here)]);
    // The keywords naming gave came as naming's: Ann's and Eve's on the trip's photo.
    assert_eq!(
        count(
            &main,
            &format!(
                "SELECT count(*) FROM face_keywords WHERE photo <> {}",
                home.0
            )
        )?,
        2
    );
    // A cover that didn't come is none, never an id a face may take later.
    assert_eq!(
        count(
            &main,
            "SELECT count(*) FROM people WHERE cover_face IS NOT NULL"
        )?,
        0
    );
    // New people never take an id given before, a deleted one's included.
    let eve_main = people.iter().find(|p| p.name == "Eve").context("Eve")?;
    assert!(eve_main.id.0 > 2, "{:?}", eve_main.id);
    Ok(())
}

#[test]
fn finding_people_is_off_until_turned_on_for_the_catalog() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.set_finds_people(false)?;
    assert!(!cat.finds_people()?);
    cat.set_finds_people(true)?;
    assert!(cat.finds_people()?);
    cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    cat.person_named("Ann")?;
    assert_eq!(cat.face_counts(MODEL)?, (1, 2, 1));
    cat.set_finds_people(false)?;
    assert!(!cat.finds_people()?);
    // Turned off, nothing found is deleted.
    assert_eq!(cat.face_counts(MODEL)?, (1, 2, 1));
    Ok(())
}

#[test]
fn naming_a_group_is_one_step_undone_and_redone_whole() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2), face(0.6, 0.8)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    // The photo had the keyword already, by hand: Undo leaves it.
    cat.add_keywords(&[ids[1]], &[vec!["People".into(), "Ann".into()]])?;
    let faces = [saved.added[0], saved.added[2]];
    let (ann, change) = cat.name_faces(&faces, "Ann")?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    cat.restore_people(&change.before)?;
    assert!(cat.people(MODEL)?.is_empty());
    assert!(
        cat.faces(MODEL)?
            .iter()
            .all(|f| f.state == FaceState::Unnamed)
    );
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    assert_eq!(keywords_of(&cat, ids[1])?, ["Ann < People"]);
    cat.restore_people(&change.after)?;
    let people = cat.people(MODEL)?;
    assert_eq!((people[0].id, people[0].faces), (ann, 2));
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

#[test]
fn merging_rejecting_and_deleting_people_undo() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2), face(0.5, 0.5)]),
    ])?;
    let (ann, _) = cat.name_faces(&[saved.added[0]], "Ann")?;
    let (annie, _) = cat.name_faces(&[saved.added[1]], "Annie")?;
    let rejected = cat.reject_faces(&[saved.added[2]], annie)?;
    let start = (
        cat.people(MODEL)?,
        cat.faces(MODEL)?,
        cat.face_rejections()?,
    );
    let merged = cat.merge_people(annie, ann)?;
    assert_eq!(cat.people(MODEL)?.len(), 1);
    cat.restore_people(&merged.before)?;
    assert_eq!(
        (
            cat.people(MODEL)?,
            cat.faces(MODEL)?,
            cat.face_rejections()?
        ),
        start
    );
    assert_eq!(keywords_of(&cat, ids[1])?, ["Annie < People"]);
    cat.restore_people(&merged.after)?;
    assert_eq!(keywords_of(&cat, ids[1])?, ["Ann < People"]);
    cat.restore_people(&merged.before)?;
    // A rejection undone is gone; done again, back.
    cat.restore_people(&rejected.before)?;
    assert!(cat.face_rejections()?.is_empty());
    cat.restore_people(&rejected.after)?;
    assert_eq!(cat.face_rejections()?, vec![(saved.added[2], annie)]);
    // A person deleted comes back with their faces.
    let deleted = cat.delete_person(annie)?;
    cat.restore_people(&deleted.before)?;
    assert_eq!(
        (
            cat.people(MODEL)?,
            cat.faces(MODEL)?,
            cat.face_rejections()?
        ),
        start
    );
    // Faces gone since are left out.
    cat.save_face_scans(&[scan(ids[1], 2, vec![])])?;
    cat.restore_people(&deleted.after)?;
    cat.restore_people(&deleted.before)?;
    assert_eq!(
        cat.people(MODEL)?
            .iter()
            .find(|p| p.id == annie)
            .context("Annie")?
            .faces,
        0
    );
    Ok(())
}

#[test]
fn set_copy_as_master_gives_the_new_master_the_peoples_keywords() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let copy = cat.create_virtual_copy(ids[0])?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.set_copy_as_master(copy)?;
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);
    // Naming gave it to the old master: it goes with the faces.
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    // Given by hand, it stays: back and forth with a keyword the photo had.
    cat.add_keywords(&[ids[0]], &[vec!["People".into(), "Ann".into()]])?;
    cat.set_copy_as_master(ids[0])?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    assert!(keywords_of(&cat, copy)?.is_empty());
    cat.set_copy_as_master(copy)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

#[test]
fn a_keyword_a_person_gave_stays_when_a_face_is_unnamed_rejected_or_merged() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
        scan(ids[2], 1, vec![face(0.1, 0.2)]),
    ])?;
    // Given by hand before any face was named.
    for id in &ids[..3] {
        cat.add_keywords(&[*id], &[vec!["People".into(), "Ann".into()]])?;
    }
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    cat.unname_faces(&[saved.added[0]])?;
    cat.reject_faces(&[saved.added[1]], ann)?;
    for id in &ids[..2] {
        assert_eq!(keywords_of(&cat, *id)?, ["Ann < People"], "{id:?}");
    }
    let (annie, _) = cat.name_faces(&[], "Annie")?;
    cat.merge_people(ann, annie)?;
    assert!(keywords_of(&cat, ids[2])?.contains(&"Ann < People".to_string()));
    // One naming gave is taken back with the name.
    let more = cat.save_face_scans(&[scan(ids[3], 1, vec![face(0.1, 0.2)])])?;
    cat.confirm_faces(&more.added, annie)?;
    cat.unname_faces(&more.added)?;
    assert!(keywords_of(&cat, ids[3])?.is_empty());
    Ok(())
}

#[test]
fn a_name_binds_only_to_a_persons_keyword_or_one_under_people() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.add_keywords(&[ids[3]], &[vec!["Places".into(), "Jordan".into()]])?;
    cat.add_keywords(&[ids[3]], &[vec!["Apple".into()]])?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    cat.name_faces(&saved.added[..1], "Jordan")?;
    cat.name_faces(&saved.added[1..], "apple")?;
    let mut names = keywords_of(&cat, ids[0])?;
    names.sort();
    assert_eq!(names, ["Jordan < People", "apple < People"]);
    Ok(())
}

/// A person's keyword taken off a photo by anything but naming (by hand, an Undo
/// of a keyword change, Read Metadata from Files, a release without people) is no
/// longer naming's: given again by hand, unnaming the face leaves it.
#[test]
fn a_keyword_taken_off_and_given_again_by_hand_is_the_users() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat
        .people(MODEL)?
        .iter()
        .find(|p| p.id == ann)
        .context("Ann")?
        .keyword;
    cat.remove_keyword(&[ids[0]], keyword)?;
    cat.add_keyword(&[ids[0]], keyword)?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    // As a release without people would: straight in the table.
    cat.confirm_faces(&saved.added, ann)?;
    cat.db_for_tests().execute(
        "DELETE FROM photo_keywords WHERE photo=? AND keyword=?",
        [ids[0].0, keyword],
    )?;
    cat.add_keyword(&[ids[0]], keyword)?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// Undoing a change of a photo's other metadata (its title here) puts its keywords back
/// without taking any off and on again: naming still gave the person's keyword, so
/// unnaming the face takes it back.
#[test]
fn undoing_other_metadata_keeps_what_naming_gave() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    let before = cat.metadata_snapshot(&ids[..1])?;
    cat.set_text(&ids[..1], crate::metadata::TextField::Title, "Harbour")?;
    let after = cat.metadata_snapshot(&ids[..1])?;
    cat.restore_metadata(&before, &after)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    cat.unname_faces(&saved.added)?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    Ok(())
}

/// Undoing a change that took the person's keyword off the photo (by hand, or Read
/// Metadata from Files) puts it back as naming gave it, while the face is still
/// theirs: unnaming the face takes it back. Once the face is no one's, the keyword put
/// back is the user's.
#[test]
fn undoing_a_keyword_taken_off_puts_back_what_naming_gave() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, named) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat.people(MODEL)?[0].keyword;
    let before = cat.metadata_snapshot(&ids[..1])?;
    cat.remove_keyword(&ids[..1], keyword)?;
    let after = cat.metadata_snapshot(&ids[..1])?;
    cat.restore_metadata(&before, &after)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    cat.unname_faces(&saved.added)?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    // Taken off again, the face unnamed meanwhile: the Undo gives it as the user's.
    cat.restore_people(&named.after)?;
    let before = cat.metadata_snapshot(&ids[..1])?;
    cat.remove_keyword(&ids[..1], keyword)?;
    let after = cat.metadata_snapshot(&ids[..1])?;
    cat.unname_faces(&saved.added)?;
    cat.restore_metadata(&before, &after)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    cat.confirm_faces(&saved.added, ann)?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// Read Metadata from Files started before all face data was deleted (in another
/// window, say) writes what it read but the files' face regions: they would bring back
/// the names deleted. Started after, it writes them.
#[test]
fn regions_read_before_all_face_data_was_deleted_are_left_out() -> Result<()> {
    use crate::xmp::regions::Region;
    let (dir, mut cat, ids) = catalog()?;
    let started = cat.face_data_deletions()?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.delete_face_data()?;
    let path = cat.photos()?[0].path.clone();
    let read = crate::xmp::descriptive::Read {
        keywords: Some(vec![vec!["Trip".into()]]),
        faces: Some(vec![Region {
            name: "Ann".into(),
            area: [0.5, 0.5, 0.2, 0.2],
        }]),
        ..Default::default()
    };
    let reads = [(ids[0], path, read.into())];
    cat.apply_file_metadata(&reads, &[], Merge::Overwrite, Some(started))?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Trip"]);
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 0);
    let now = cat.face_data_deletions()?;
    cat.apply_file_metadata(&reads, &[], Merge::Overwrite, Some(now))?;
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 1);
    Ok(())
}

/// A scan of an older version of a file, saved late (by another window, say), never
/// replaces the scan of the version the photo's checksum was last read from: the
/// faces named since keep their names.
#[test]
fn a_late_scan_of_an_older_version_is_refused() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    // The file changed, and its checksum was read again: the scan of that version
    // replaces the first.
    cat.db_for_tests().execute(
        "INSERT INTO photo_checksums(photo, size, quick_hash, identity, version)
         VALUES (?, 1, '0', ?, 1)",
        rusqlite::params![ids[0].0, serde_json::to_string(&identity(2))?],
    )?;
    let newer = cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.6, 0.8)])])?;
    assert_eq!(newer.added.len(), 1);
    cat.name_faces(&newer.added, "Ann")?;
    let late = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    assert!(late.added.is_empty() && late.removed.is_empty());
    assert_eq!(cat.face_scans(MODEL)?[&ids[0]], identity(2));
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].state, FaceState::Confirmed);
    Ok(())
}

/// Undo and Redo of a naming after Set Copy as Master moved its faces: the person's
/// keyword follows the faces to the new master, and the old one is left alone.
#[test]
fn undoing_a_name_after_set_copy_as_master_follows_the_faces() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let copy = cat.create_virtual_copy(ids[0])?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (_, change) = cat.name_faces(&saved.added, "Ann")?;
    cat.set_copy_as_master(copy)?;
    cat.restore_people(&change.before)?;
    assert_eq!(cat.faces(MODEL)?[0].state, FaceState::Unnamed);
    assert!(keywords_of(&cat, copy)?.is_empty());
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    cat.restore_people(&change.after)?;
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    Ok(())
}

/// A keyword a person was named by stays a person's keyword once the person is gone,
/// removed, merged into another or deleted with all face data, so Remove Person Info
/// still leaves it out of exports; also through Import from Another Catalog.
#[test]
fn a_keyword_stays_a_persons_once_the_person_goes() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    let keyword_of = |cat: &Catalog, person: PersonId| -> Result<i64> {
        Ok(cat
            .people(MODEL)?
            .iter()
            .find(|p| p.id == person)
            .context("person")?
            .keyword)
    };
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    let (bo, _) = cat.name_faces(&saved.added[1..], "Bo")?;
    let (cy, _) = cat.name_faces(&[], "Cy")?;
    let (ann_k, bo_k, cy_k) = (
        keyword_of(&cat, ann)?,
        keyword_of(&cat, bo)?,
        keyword_of(&cat, cy)?,
    );
    cat.delete_person(cy)?;
    cat.merge_people(bo, ann)?;
    let marked = cat.person_keywords()?;
    assert!(
        [ann_k, bo_k, cy_k].iter().all(|k| marked.contains(k)),
        "{marked:?}"
    );
    cat.delete_face_data()?;
    let marked = cat.person_keywords()?;
    assert!(
        [ann_k, bo_k, cy_k].iter().all(|k| marked.contains(k)),
        "{marked:?}"
    );
    // Brought with the photos that have it into another catalog, it is a person's
    // keyword there too.
    cat.add_keyword(&ids[..1], cy_k)?;
    drop(cat);
    let other = dir.path().join("Other.rawmakase");
    let mut into = Catalog::create(&other)?;
    into.import_catalog(&dir.path().join("Photos.rawmakase"), || true)?;
    let names = keyword_labels(&into.keyword_list()?);
    let marked = into.person_keywords()?;
    for name in ["Ann < People", "Cy < People"] {
        let id = names
            .iter()
            .find(|(_, n)| n.as_str() == name)
            .map(|(id, _)| *id)
            .context("keyword")?;
        assert!(marked.contains(&id), "{name}");
    }
    Ok(())
}

/// Scans are saved only while finding people is on, as the catalog says at the time:
/// another window's scan, saved after this one deleted all face data or turned
/// finding people off, keeps nothing.
#[test]
fn a_scan_saved_once_finding_people_is_off_keeps_nothing() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    cat.delete_face_data()?;
    let saved = other.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    assert!(saved.off && saved.added.is_empty());
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 0);
    assert_eq!(count(&cat, "SELECT count(*) FROM face_scans")?, 0);
    cat.set_finds_people(true)?;
    let saved = other.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    assert!(!saved.off && saved.added.len() == 1);
    Ok(())
}

/// An Undo after the photo was scanned again, its face's name carried to the face found
/// again: the faces the change touched are gone, so the photo and its keywords are
/// left as they are, and no confirmed face is left without its person's keyword.
#[test]
fn undoing_a_name_whose_face_was_found_again_leaves_the_photo_alone() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, change) = cat.name_faces(&saved.added, "Ann")?;
    cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.11, 0.2)])])?;
    cat.restore_people(&change.before)?;
    let faces = cat.faces(MODEL)?;
    assert_eq!(
        (faces[0].person, faces[0].state),
        (Some(ann), FaceState::Confirmed)
    );
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// Undo of a change puts back only the rejections it changed: a rejection a rescan
/// carried to a face found again, on a photo the change didn't touch, stays.
#[test]
fn undo_keeps_a_rejection_a_rescan_carried_elsewhere() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let a = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let b = cat.save_face_scans(&[scan(ids[1], 1, vec![face(0.5, 0.5)])])?;
    let ann = cat.person_named("Ann")?;
    cat.reject_faces(&a.added, ann)?;
    let change = cat.confirm_faces(&b.added, ann)?;
    // Photo a is scanned again: its rejection goes with the face found again.
    let again = cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.1, 0.2)])])?;
    assert_eq!(cat.face_rejections()?, vec![(again.added[0], ann)]);
    cat.restore_people(&change.before)?;
    assert_eq!(cat.face_rejections()?, vec![(again.added[0], ann)]);
    assert_eq!(
        cat.faces(MODEL)?
            .iter()
            .filter(|f| f.state == FaceState::Confirmed)
            .count(),
        0
    );
    cat.restore_people(&change.after)?;
    assert_eq!(cat.face_rejections()?, vec![(again.added[0], ann)]);
    Ok(())
}

/// Grouping's start, read on a connection of another thread, is the catalog's.
#[test]
fn a_face_reader_reads_what_grouping_starts_from() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    cat.reject_faces(&saved.added[1..], ann)?;
    cat.save_face_grouping(
        MODEL,
        &saved.added.iter().copied().collect(),
        &BTreeMap::from([(saved.added[1], 12)]),
        &BTreeMap::new(),
    )?;
    let reader = cat.face_reader();
    let read = std::thread::spawn(move || reader.read(MODEL))
        .join()
        .unwrap()?;
    assert_eq!(read.faces, cat.faces(MODEL)?);
    assert_eq!(read.rejections, cat.face_rejections()?);
    Ok(())
}

/// A sidecar's face regions, as Lightroom or digiKam wrote them, suggest names for the
/// faces a scan finds where they are: the region in the frame the file is stored in,
/// the scan's face upright as its orientation shows it. Nothing shows and no person or
/// keyword is made until the user confirms a name, which is one step for Undo; a name
/// the photo has as a person's keyword already is that keyword, another goes under
/// People.
#[test]
fn face_regions_read_from_files_suggest_names_for_the_faces_found_there() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let sidecar = |name: &str, regions: &str, subject: &str| -> Result<()> {
        std::fs::write(
            dir.path().join("photos").join(format!("{name}.xmp")),
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#">
 <dc:subject><rdf:Bag>{subject}</rdf:Bag></dc:subject>
 <mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag>{regions}</rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>
</rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
        )?;
        Ok(())
    };
    let region = |name: &str, [x, y, w, h]: [f32; 4]| {
        format!(
            r#"<rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="{x}" stArea:y="{y}" stArea:w="{w}" stArea:h="{h}" stArea:unit="normalized"/><mwg-rs:Name>{name}</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li>"#
        )
    };
    // a.arw, stored upside down (3): its face upright at the top left (centre 0.2,
    // 0.1) is at the bottom right as stored.
    sidecar("a", &region("Marie", [0.8, 0.9, 0.1, 0.05]), "")?;
    // b.arw already has the flat keyword its region names.
    sidecar(
        "b",
        &region("Pierre", [0.5, 0.5, 0.2, 0.2]),
        "<rdf:li>Pierre</rdf:li>",
    )?;
    let words = cat.keyword_list()?.len();
    cat.set_finds_people(false)?;
    cat.read_metadata_from_files(&ids[..2])?;
    // Read with finding people off: nothing anyone sees, no person, no keyword.
    assert!(cat.people(MODEL)?.is_empty());
    assert_eq!(
        cat.keyword_list()?.len(),
        words + 1,
        "Pierre, from dc:subject"
    );
    let mut a = scan(ids[0], 1, vec![face(0.15, 0.2)]);
    a.faces[0].bbox = [0.15, 0.075, 0.1, 0.05];
    a.orientation = Some(3);
    let mut b = scan(ids[1], 1, vec![face(0.4, 0.4)]);
    b.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
    cat.set_finds_people(true)?;
    cat.save_face_scans(&[a, b])?;
    // The regions themselves are no faces of the models', nor grouped, nor counted.
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces.len(), 2);
    assert!(faces.iter().all(|f| f.state == FaceState::Unnamed));
    let (fa, fb) = (faces[0].id, faces[1].id);
    let suggested = cat.faces_named_elsewhere(MODEL)?;
    assert_eq!(suggested.get(&fa).map(String::as_str), Some("Marie"));
    assert_eq!(suggested.get(&fb).map(String::as_str), Some("Pierre"));
    assert!(
        keywords_of(&cat, ids[0])?.is_empty(),
        "suggested, not named"
    );
    assert!(cat.people(MODEL)?.is_empty());
    // Confirmed: Marie goes under People; Pierre is the keyword b has.
    let (_, change) = cat.name_faces(&[fa], "Marie")?;
    cat.name_faces(&[fb], "Pierre")?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Marie < People"]);
    assert_eq!(keywords_of(&cat, ids[1])?, ["Pierre"]);
    let marie = cat
        .people(MODEL)?
        .into_iter()
        .find(|p| p.name == "Marie")
        .context("Marie")?;
    assert_eq!((marie.faces, marie.photos), (1, 1));
    // Undo puts the suggestion back.
    cat.restore_people(&change.before)?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    assert_eq!(
        cat.faces_named_elsewhere(MODEL)?
            .get(&fa)
            .map(String::as_str),
        Some("Marie")
    );
    cat.restore_people(&change.after)?;
    // Unnamed again, the keyword naming gave goes (a region doesn't hold it there),
    // and the suggestion with it: the user decided.
    cat.unname_faces(&[fa])?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    assert!(!cat.faces_named_elsewhere(MODEL)?.contains_key(&fa));
    // A file whose regions were all removed clears the photo's.
    sidecar("a", "", "")?;
    cat.read_metadata_from_files(&ids[..1])?;
    let regions = |photo: PhotoId| {
        count(
            &cat,
            &format!(
                "SELECT count(*) FROM faces WHERE model='mwg-rs' AND photo={}",
                photo.0
            ),
        )
    };
    assert_eq!((regions(ids[0])?, regions(ids[1])?), (0, 1));
    Ok(())
}

/// A name a region suggested is, confirmed, a keyword the photo has only where that
/// keyword may be a person's: already someone's, top-level (Lightroom's flat person
/// keywords) or under People. "Places › Jordan" is a place, so Jordan goes under
/// People.
#[test]
fn a_regions_name_binds_only_to_a_keyword_of_the_photos_that_may_be_a_person() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    cat.add_keywords(&[ids[0]], &[vec!["Places".into(), "Jordan".into()]])?;
    cat.add_keywords(&[ids[1]], &[vec!["Pierre".into()]])?;
    cat.add_keywords(&[ids[1]], &[vec!["Places".into(), "Pierre".into()]])?;
    let region = |name: &str| Region {
        name: name.into(),
        area: [0.5, 0.5, 0.2, 0.2],
    };
    cat.db.write(|w| {
        super::people::import_regions(w, ids[0], super::people::MWG, &[region("Jordan")], true)?;
        super::people::import_regions(w, ids[1], super::people::MWG, &[region("Pierre")], true)
    })?;
    let at = |photo: PhotoId| {
        let mut s = scan(photo, 1, vec![face(0.4, 0.4)]);
        s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
        s
    };
    let saved = cat.save_face_scans(&[at(ids[0]), at(ids[1])])?;
    cat.name_faces(&saved.added[..1], "Jordan")?;
    cat.name_faces(&saved.added[1..], "Pierre")?;
    let mut people: Vec<(String, String)> = Vec::new();
    let labels = keyword_labels(&cat.keyword_list()?);
    for p in cat.people(MODEL)? {
        people.push((p.name.clone(), labels[&p.keyword].clone()));
    }
    people.sort();
    assert_eq!(
        people,
        [
            ("Jordan".to_string(), "Jordan < People".to_string()),
            ("Pierre".to_string(), "Pierre".to_string())
        ]
    );
    Ok(())
}

/// A face rejected for a person is never suggested their name by a region read
/// afterwards, on a rescan either; one named or unnamed keeps the user's decision.
#[test]
fn a_region_never_suggests_a_name_the_face_was_rejected_for() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let at = |photo: PhotoId, n: u64| {
        let mut s = scan(photo, n, vec![face(0.4, 0.4)]);
        s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
        s
    };
    let first = cat.save_face_scans(&[at(ids[0], 1), at(ids[1], 1)])?;
    let (ann, _) = cat.name_faces(&first.added[1..], "Ann")?;
    cat.reject_faces(&first.added[..1], ann)?;
    let region = Region {
        name: "ann".into(),
        area: [0.5, 0.5, 0.2, 0.2],
    };
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[0],
            super::people::MWG,
            std::slice::from_ref(&region),
            true,
        )
    })?;
    let again = cat.save_face_scans(&[at(ids[0], 2)])?;
    assert!(
        !cat.faces_named_elsewhere(MODEL)?
            .contains_key(&again.added[0]),
        "rejected for Ann"
    );
    // A face the user dismissed the suggestion for keeps that decision on a rescan.
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[2],
            super::people::MWG,
            std::slice::from_ref(&region),
            true,
        )
    })?;
    let third = cat.save_face_scans(&[at(ids[2], 1)])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?
            .contains_key(&third.added[0])
    );
    cat.unname_faces(&third.added)?;
    let rescanned = cat.save_face_scans(&[at(ids[2], 2)])?;
    assert!(
        !cat.faces_named_elsewhere(MODEL)?
            .contains_key(&rescanned.added[0])
    );
    Ok(())
}

/// Regions go to the faces they overlap most, all faces of a photo together, not to
/// whichever the detector found first; and a region whose person a face found again
/// already is names no other face.
#[test]
fn regions_go_to_the_faces_they_overlap_most() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let region = |name: &str, x: f32| Region {
        name: name.into(),
        area: [x, 0.5, 0.2, 0.2],
    };
    let at = |photo: PhotoId, n: u64, xs: &[f32]| {
        let mut s = scan(photo, n, xs.iter().map(|x| face(*x, 0.4)).collect());
        for (f, x) in s.faces.iter_mut().zip(xs) {
            f.bbox = [*x, 0.4, 0.2, 0.2];
        }
        s
    };
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[0],
            super::people::MWG,
            &[region("Ann", 0.32), region("Bo", 0.5)],
            true,
        )
    })?;
    // The first face overlaps Bo more than Ann, the second Bo far more.
    let saved = cat.save_face_scans(&[at(ids[0], 1, &[0.32, 0.41])])?;
    let named = cat.faces_named_elsewhere(MODEL)?;
    let names: Vec<Option<&str>> = saved
        .added
        .iter()
        .map(|f| named.get(f).map(String::as_str))
        .collect();
    assert_eq!(names, [Some("Ann"), Some("Bo")]);
    // Ann, named here, found again beside a new face that overlaps her region too.
    let first = cat.save_face_scans(&[at(ids[1], 1, &[0.4])])?;
    cat.name_faces(&first.added, "Ann")?;
    cat.db.write(|w| {
        super::people::import_regions(w, ids[1], super::people::MWG, &[region("Ann", 0.5)], true)
    })?;
    let again = cat.save_face_scans(&[at(ids[1], 2, &[0.4, 0.47])])?;
    assert!(
        !cat.faces_named_elsewhere(MODEL)?
            .contains_key(&again.added[1])
    );
    Ok(())
}

/// Regions suggest names only on photos whose file is stored upright, mirrored or
/// upside down (EXIF orientations 1 to 4): turned a quarter (5 to 8), the frame other
/// applications keep regions in is not yet measured on real files, and a region read
/// in the wrong frame could name a stranger.
#[test]
fn regions_suggest_names_only_on_photos_not_turned_a_quarter() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    // Square, centred faces and regions: the same place in every orientation.
    for photo in &ids[..3] {
        cat.db.write(|w| {
            super::people::import_regions(
                w,
                *photo,
                super::people::MWG,
                &[Region {
                    name: "Ann".into(),
                    area: [0.5, 0.5, 0.2, 0.2],
                }],
                true,
            )
        })?;
    }
    let at = |photo: PhotoId, orientation: Option<u8>| {
        let mut s = scan(photo, 1, vec![face(0.4, 0.4)]);
        s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
        s.orientation = orientation;
        s
    };
    // Turned upside down, a quarter, and by what the preview's decoding didn't say.
    let saved =
        cat.save_face_scans(&[at(ids[0], Some(3)), at(ids[1], Some(6)), at(ids[2], None)])?;
    let named = cat.faces_named_elsewhere(MODEL)?;
    assert!(named.contains_key(&saved.added[0]));
    assert!(!named.contains_key(&saved.added[1]));
    assert!(!named.contains_key(&saved.added[2]));
    Ok(())
}

/// An export writes a named face's region only while the photo has the person's
/// keyword and the keyword is included on export: a region never names someone the
/// exported keywords leave out.
#[test]
fn exported_regions_follow_the_persons_keyword() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let named = |cat: &Catalog| -> Result<Vec<String>> {
        Ok(cat
            .named_faces(ids[0], MODEL)?
            .faces
            .into_iter()
            .map(|(n, _)| n)
            .collect())
    };
    assert_eq!(named(&cat)?, ["Ann"]);
    let keyword = cat
        .people(MODEL)?
        .into_iter()
        .find(|p| p.id == ann)
        .context("Ann")?
        .keyword;
    cat.db_for_tests().execute(
        "INSERT INTO keyword_export(keyword, include, parents) VALUES (?1, 0, 1)",
        [keyword],
    )?;
    assert!(named(&cat)?.is_empty(), "not included on export");
    cat.db_for_tests()
        .execute("DELETE FROM keyword_export WHERE keyword=?1", [keyword])?;
    cat.remove_keyword(&[ids[0]], keyword)?;
    assert!(named(&cat)?.is_empty(), "taken off the photo by hand");
    Ok(())
}

/// Read Metadata from Files takes a photo's regions from its file as it is now: a file
/// that no longer has any (its Regions element gone) leaves none behind.
#[test]
fn reading_a_file_without_regions_clears_the_photos() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let sidecar = |body: &str| {
        std::fs::write(
            dir.path().join("photos").join("a.xmp"),
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#">{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
        )
    };
    sidecar(
        r#"<mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name>Ann</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>"#,
    )?;
    cat.read_metadata_from_files(&ids[..1])?;
    let regions = |cat: &Catalog| count(cat, "SELECT count(*) FROM faces WHERE model='mwg-rs'");
    assert_eq!(regions(&cat)?, 1);
    sidecar(r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default">A</rdf:li></rdf:Alt></dc:title>"#)?;
    cat.read_metadata_from_files(&ids[..1])?;
    assert_eq!(regions(&cat)?, 0);
    Ok(())
}

/// A name a region suggested that is already a person's name is that person, even on a
/// photo with a flat keyword of that name: the photo's keywords count only where no
/// one has the name yet.
#[test]
fn a_suggested_name_someone_has_is_them() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let first = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    let (ann, _) = cat.name_faces(&first.added, "Ann")?;
    // A flat "Ann" of the photo's own, as Lightroom writes person keywords.
    let (flat, _) = cat.create_keyword("Ann", None)?;
    cat.add_keyword(&[ids[1]], flat)?;
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[1],
            super::people::MWG,
            &[Region {
                name: "Ann".into(),
                area: [0.5, 0.5, 0.2, 0.2],
            }],
            true,
        )
    })?;
    let mut s = scan(ids[1], 1, vec![face(0.4, 0.4)]);
    s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
    let second = cat.save_face_scans(&[s])?;
    let (named, _) = cat.name_faces(&second.added, "Ann")?;
    assert_eq!(named, ann);
    assert_eq!(cat.people(MODEL)?.len(), 1);
    Ok(())
}

/// Confirming a face as the person whose name a region there suggested makes the
/// photo's own keyword of that name a person's keyword too, where someone has the name
/// already, so Remove Person Info leaves it out: named, or confirmed from a suggestion,
/// also on a photo that has the person's keyword already. A keyword of that name
/// elsewhere ("Places › Ann") stays what it is.
#[test]
fn confirming_a_regions_name_makes_the_photos_keyword_a_persons() -> Result<()> {
    use crate::xmp::regions::Region;
    for confirm in [false, true] {
        let (_dir, mut cat, ids) = catalog()?;
        let first = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
        let (ann, _) = cat.name_faces(&first.added, "Ann")?;
        let theirs = cat.people(MODEL)?[0].keyword;
        let (flat, _) = cat.create_keyword("Ann", None)?;
        let (places, _) = cat.create_keyword("Places", None)?;
        let (place, _) = cat.create_keyword("Ann", Some(places))?;
        cat.add_keyword(&[ids[1]], flat)?;
        cat.add_keyword(&[ids[1]], place)?;
        if confirm {
            cat.add_keyword(&[ids[1]], theirs)?;
        }
        cat.db.write(|w| {
            super::people::import_regions(
                w,
                ids[1],
                super::people::MWG,
                &[Region {
                    name: "Ann".into(),
                    area: [0.5, 0.5, 0.2, 0.2],
                }],
                true,
            )
        })?;
        let mut s = scan(ids[1], 1, vec![face(0.4, 0.4)]);
        s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
        let second = cat.save_face_scans(&[s])?;
        assert!(!cat.person_keywords()?.contains(&flat));
        if confirm {
            cat.confirm_faces(&second.added, ann)?;
        } else {
            cat.name_faces(&second.added, "Ann")?;
        }
        let marked = cat.person_keywords()?;
        assert!(marked.contains(&flat), "confirm: {confirm}");
        assert!(!marked.contains(&place), "confirm: {confirm}");
        assert_eq!(cat.people(MODEL)?.len(), 1);
    }
    Ok(())
}

/// Rejecting a face for a person settles a suggestion of their name whatever its
/// letters' case, accented ones too.
#[test]
fn rejecting_settles_a_suggestion_in_any_case() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let first = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    let (emile, _) = cat.name_faces(&first.added, "Émile")?;
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[1],
            super::people::MWG,
            &[Region {
                name: "émile".into(),
                area: [0.5, 0.5, 0.2, 0.2],
            }],
            true,
        )
    })?;
    let mut s = scan(ids[1], 1, vec![face(0.4, 0.4)]);
    s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
    let second = cat.save_face_scans(&[s])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?
            .contains_key(&second.added[0])
    );
    cat.reject_faces(&second.added, emile)?;
    assert!(
        !cat.faces_named_elsewhere(MODEL)?
            .contains_key(&second.added[0])
    );
    Ok(())
}

/// A suggestion lasts only while a region suggests it: the region removed, the name is
/// no longer suggested, on a rescan either; the user's decisions are what a rescan
/// keeps.
#[test]
fn a_suggestion_goes_with_its_region() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let regions = |cat: &mut Catalog, names: &[&str]| -> Result<()> {
        let regions: Vec<Region> = names
            .iter()
            .map(|n| Region {
                name: (*n).into(),
                area: [0.5, 0.5, 0.2, 0.2],
            })
            .collect();
        cat.db
            .write(|w| super::people::import_regions(w, ids[0], super::people::MWG, &regions, true))
    };
    let at = |n: u64| {
        let mut s = scan(ids[0], n, vec![face(0.4, 0.4)]);
        s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
        s
    };
    regions(&mut cat, &["Ann"])?;
    let first = cat.save_face_scans(&[at(1)])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?
            .contains_key(&first.added[0])
    );
    regions(&mut cat, &[])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?.is_empty(),
        "the region is gone"
    );
    let again = cat.save_face_scans(&[at(2)])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?.is_empty(),
        "nor on a rescan"
    );
    // A region renamed suggests its new name on the next scan.
    regions(&mut cat, &["Bo"])?;
    let third = cat.save_face_scans(&[at(3)])?;
    let _ = again;
    assert_eq!(
        cat.faces_named_elsewhere(MODEL)?
            .get(&third.added[0])
            .map(String::as_str),
        Some("Bo")
    );
    Ok(())
}

/// Two regions of one name on a photo (written twice, or by a master and its virtual
/// copy) suggest that name for one face only, the one it fits best.
#[test]
fn a_name_is_suggested_for_one_face_of_a_photo() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let region = |x: f32| Region {
        name: "Ann".into(),
        area: [x, 0.5, 0.2, 0.2],
    };
    cat.db.write(|w| {
        super::people::import_regions(
            w,
            ids[0],
            super::people::MWG,
            &[region(0.3), region(0.72)],
            true,
        )
    })?;
    let mut s = scan(ids[0], 1, vec![face(0.2, 0.4), face(0.6, 0.4)]);
    s.faces[0].bbox = [0.2, 0.4, 0.2, 0.2];
    s.faces[1].bbox = [0.6, 0.4, 0.2, 0.2];
    let saved = cat.save_face_scans(&[s])?;
    let named = cat.faces_named_elsewhere(MODEL)?;
    assert_eq!(named.len(), 1);
    assert!(named.contains_key(&saved.added[0]), "the closer fit");
    Ok(())
}

/// A region renamed only in case ("ann" to "Ann") still holds the suggestion it made:
/// names compare as keywords do.
#[test]
fn a_region_renamed_in_case_keeps_its_suggestion() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    let regions = |cat: &mut Catalog, name: &str| -> Result<()> {
        let region = Region {
            name: name.into(),
            area: [0.5, 0.5, 0.2, 0.2],
        };
        cat.db.write(|w| {
            super::people::import_regions(
                w,
                ids[0],
                super::people::MWG,
                std::slice::from_ref(&region),
                true,
            )
        })
    };
    regions(&mut cat, "ann")?;
    let mut s = scan(ids[0], 1, vec![face(0.4, 0.4)]);
    s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
    let saved = cat.save_face_scans(&[s])?;
    regions(&mut cat, "Ann")?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?
            .contains_key(&saved.added[0])
    );
    Ok(())
}

/// Several confirmed faces said not to be a person at once: each nobody's and never
/// suggested for them again; a photo loses the keyword only where naming gave it, one
/// that had it by hand keeps it; one step for Undo.
#[test]
fn confirmed_faces_said_not_to_be_someone_at_once() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat.people(MODEL)?[0].keyword;
    // Photo b had Ann's keyword by hand before it was named: remove the provenance as
    // a hand-given keyword would have none.
    cat.db_for_tests()
        .execute("DELETE FROM face_keywords WHERE photo=?1", [ids[1].0])?;
    let change = cat.reject_faces(&saved.added, ann)?;
    let faces = cat.faces(MODEL)?;
    assert!(
        faces
            .iter()
            .all(|f| f.person.is_none() && f.state == FaceState::Unnamed)
    );
    let rejected = cat.face_rejections()?;
    assert!(saved.added.iter().all(|f| rejected.contains(&(*f, ann))));
    let has = |cat: &Catalog, photo: PhotoId| -> Result<bool> {
        Ok(count(
            cat,
            &format!(
                "SELECT count(*) FROM photo_keywords WHERE photo={} AND keyword={keyword}",
                photo.0
            ),
        )? > 0)
    };
    assert!(!has(&cat, ids[0])?, "naming gave it");
    assert!(has(&cat, ids[1])?, "given by hand");
    cat.restore_people(&change.before)?;
    assert!(cat.faces(MODEL)?.iter().all(|f| f.person == Some(ann)));
    assert!(cat.face_rejections()?.is_empty());
    assert!(has(&cat, ids[0])?);
    Ok(())
}

/// Undoing a person's removal after their name was given to someone new, whose face
/// found again keeps it outside any change: one keyword names one person, so the
/// person put back takes the newer one's faces rather than failing.
#[test]
fn undoing_a_removal_after_the_name_was_given_again_keeps_one_person() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    let removed = cat.delete_person(ann)?;
    let (again, named) = cat.name_faces(&saved.added[1..], "Ann")?;
    assert_ne!(again, ann);
    // Found again: the face keeps the name, outside the naming's reach.
    cat.save_face_scans(&[scan(ids[1], 2, vec![face(0.11, 0.2)])])?;
    cat.restore_people(&named.before)?;
    cat.restore_people(&removed.before)?;
    let people = cat.people(MODEL)?;
    assert_eq!(people.len(), 1, "{people:?}");
    assert_eq!(
        (people[0].id, people[0].faces, people[0].photos),
        (ann, 2, 2)
    );
    for id in &ids[..2] {
        assert_eq!(keywords_of(&cat, *id)?, ["Ann < People"], "{id:?}");
    }
    // Redone, still one person by that name.
    cat.restore_people(&removed.after)?;
    cat.restore_people(&named.after)?;
    let people = cat.people(MODEL)?;
    assert_eq!(people.len(), 1, "{people:?}");
    assert_eq!(people[0].name, "Ann");
    Ok(())
}

/// A person whose keyword is deleted in the Keyword List is nobody's name: their
/// faces read as unnamed, for grouping and the People view alike, grouping groups
/// them and suggests no one as them, and the person isn't counted. Undo of the
/// deletion brings the person back with their faces.
#[test]
fn a_person_whose_keyword_is_deleted_is_nobody_until_undo() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    let keyword = cat.people(MODEL)?[0].keyword;
    let deleted = cat.delete_keywords(&[keyword])?;
    assert!(cat.people(MODEL)?.is_empty());
    let nobodys = |faces: Vec<StoredFace>| {
        assert_eq!(faces.len(), 2);
        assert!(
            faces
                .iter()
                .all(|f| f.person.is_none() && f.state == FaceState::Unnamed),
            "{faces:?}"
        );
    };
    nobodys(cat.faces(MODEL)?);
    nobodys(cat.faces_shown(MODEL)?);
    nobodys(cat.faces_with_ids(&saved.added)?);
    nobodys(
        cat.faces_in(ids[0])?
            .into_iter()
            .chain(cat.faces_in(ids[1])?)
            .collect(),
    );
    nobodys(cat.face_reader().read(MODEL)?.faces);
    assert_eq!(cat.face_counts(MODEL)?.2, 0);
    // Grouped together; a grouping that read Ann before her keyword went suggests
    // no one as her.
    let known: BTreeSet<FaceId> = saved.added.iter().copied().collect();
    let groups: BTreeMap<FaceId, i64> = saved.added.iter().map(|f| (*f, 7)).collect();
    cat.save_face_grouping(MODEL, &known, &groups, &BTreeMap::new())?;
    let suggestions: BTreeMap<FaceId, PersonId> = [(saved.added[1], ann)].into();
    cat.save_face_grouping(MODEL, &known, &groups, &suggestions)?;
    let shown = cat.faces_shown(MODEL)?;
    assert!(
        shown
            .iter()
            .all(|f| f.cluster == Some(7) && f.person.is_none()),
        "{shown:?}"
    );
    // Named as someone new, and that undone.
    let (bea, named) = cat.name_faces(&saved.added[..1], "Bea")?;
    assert_eq!(cat.faces(MODEL)?[0].person, Some(bea));
    cat.restore_people(&named.before)?;
    nobodys(cat.faces(MODEL)?);
    // The keyword's deletion undone: Ann is back with her face.
    cat.restore_keywords(&deleted.before)?;
    let people: Vec<(PersonId, usize)> = cat
        .people(MODEL)?
        .iter()
        .filter(|p| p.name == "Ann")
        .map(|p| (p.id, p.faces))
        .collect();
    assert_eq!(people, [(ann, 1)]);
    let faces = cat.faces(MODEL)?;
    assert_eq!(
        (faces[0].person, faces[0].state),
        (Some(ann), FaceState::Confirmed)
    );
    assert_eq!(
        (faces[1].person, faces[1].state),
        (None, FaceState::Unnamed)
    );
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    // Redone, nobody's again; undone, Ann's.
    cat.restore_keywords(&deleted.after)?;
    nobodys(cat.faces(MODEL)?);
    cat.restore_keywords(&deleted.before)?;
    assert_eq!(cat.faces(MODEL)?[0].person, Some(ann));
    // Unnamed, the face isn't left in the group it was given while nobody's: a
    // confirmed face's group means nothing until grouping gives it one.
    cat.unname_faces(&saved.added[..1])?;
    assert_eq!(cat.faces(MODEL)?[0].cluster, None);
    Ok(())
}

/// Undoing a person's rename or the deletion of their keyword (here *People* with
/// everything in it) puts back that naming gave the keyword: unnaming the face then
/// takes it back.
#[test]
fn undoing_a_keyword_change_keeps_what_naming_gave() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    cat.name_faces(&saved.added[..1], "Ann")?;
    cat.name_faces(&saved.added[1..], "Bo")?;
    let ann = cat.people(MODEL)?[0].keyword;
    let renamed = cat.rename_keyword(ann, "Anne")?;
    cat.restore_keywords(&renamed.before)?;
    cat.unname_faces(&saved.added[..1])?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    let people = cat
        .keyword_list()?
        .iter()
        .find(|k| k.name == "People")
        .context("People")?
        .id;
    let deleted = cat.delete_keywords(&[people])?;
    cat.restore_keywords(&deleted.before)?;
    assert_eq!(cat.people(MODEL)?.len(), 2);
    assert_eq!(keywords_of(&cat, ids[1])?, ["Bo < People"]);
    // Redone and undone again, still as naming gave it.
    cat.restore_keywords(&deleted.after)?;
    assert!(cat.people(MODEL)?.is_empty());
    cat.restore_keywords(&deleted.before)?;
    cat.unname_faces(&saved.added[1..])?;
    assert!(keywords_of(&cat, ids[1])?.is_empty());
    // A rename redone keeps it too.
    cat.confirm_faces(&saved.added[..1], cat.people(MODEL)?[0].id)?;
    cat.restore_keywords(&renamed.after)?;
    cat.unname_faces(&saved.added[..1])?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    Ok(())
}

/// A face whose stored vector isn't finite has no vector: grouping, which skips faces
/// without one, never compares it.
#[test]
fn a_vector_that_is_not_finite_is_read_as_none() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let mut broken = face(0.1, 0.2);
    broken.embedding = vec![f32::NAN, 1.0, 0.5];
    let mut infinite = face(0.5, 0.2);
    infinite.embedding = vec![f32::INFINITY, 0.0, 0.0];
    cat.save_face_scans(&[scan(ids[0], 1, vec![broken, infinite, face(0.8, 0.2)])])?;
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces.len(), 3);
    assert!(faces[0].embedding.is_empty() && faces[1].embedding.is_empty());
    assert_eq!(faces[2].embedding, face(0.8, 0.2).embedding);
    let read = cat.face_reader().read(MODEL)?.faces;
    assert!(read[0].embedding.is_empty() && read[1].embedding.is_empty());
    Ok(())
}

/// A virtual copy made of a photo naming gave a person's keyword has it as naming
/// gave it: once Set Copy as Master moves the faces to the copy, unnaming takes the
/// keyword back there.
#[test]
fn a_virtual_copy_has_the_keywords_naming_gave_as_naming_gave_them() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    let copy = cat.create_virtual_copy(ids[0])?;
    cat.set_copy_as_master(copy)?;
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    cat.unname_faces(&saved.added)?;
    assert!(keywords_of(&cat, copy)?.is_empty());
    Ok(())
}

/// A person is made under the top-level *People*, never under a *People* nested in
/// another keyword.
#[test]
fn a_person_is_made_under_the_top_level_people() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.add_keywords(&[ids[3]], &[vec!["Events".into(), "People".into()]])?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2), face(0.5, 0.5)])])?;
    cat.name_faces(&saved.added[..1], "Ann")?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    // With a top-level People too, that one.
    cat.person_named("Bo")?;
    cat.name_faces(&saved.added[1..], "Bo")?;
    let mut names = keywords_of(&cat, ids[0])?;
    names.sort();
    assert_eq!(names, ["Ann < People", "Bo < People"]);
    let nested = cat
        .keyword_list()?
        .iter()
        .filter(|k| k.name == "People")
        .count();
    assert_eq!(nested, 2, "Events › People and People");
    let mut labels: Vec<String> = keyword_labels(&cat.keyword_list()?).into_values().collect();
    labels.sort();
    assert_eq!(
        labels,
        [
            "Ann < People",
            "Bo < People",
            "Events",
            "People",
            "People < Events"
        ]
    );
    Ok(())
}

/// Removing a person leaves their keyword on the photos as the user's: naming someone
/// of that name there again and unnaming them leaves it. Undo of the removal puts back
/// that naming gave it.
#[test]
fn a_keyword_left_by_a_removed_person_is_the_users() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let removed = cat.delete_person(ann)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    // Undone, then unnamed: naming gave it, so it goes.
    cat.restore_people(&removed.before)?;
    cat.unname_faces(&saved.added)?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    // Named and removed again; then named again and unnamed: the keyword the removal
    // left stays.
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    cat.delete_person(ann)?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// Read Metadata from Files takes a file with no XMP at all, its sidecar deleted, as
/// having no face regions; a file that can't be read (offline) keeps the photo's.
#[test]
fn reading_a_file_without_any_xmp_clears_its_regions_but_not_an_offline_ones() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let region = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#"><mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name>Ann</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let photos = dir.path().join("photos");
    for name in ["a", "b"] {
        std::fs::write(photos.join(format!("{name}.xmp")), region)?;
    }
    cat.read_metadata_from_files(&ids[..2])?;
    let regions = |cat: &Catalog, photo: PhotoId| {
        count(
            cat,
            &format!(
                "SELECT count(*) FROM faces WHERE model='mwg-rs' AND photo={}",
                photo.0
            ),
        )
    };
    assert_eq!((regions(&cat, ids[0])?, regions(&cat, ids[1])?), (1, 1));
    std::fs::remove_file(photos.join("a.xmp"))?;
    // b offline: its file and sidecar out of reach.
    std::fs::remove_file(photos.join("b.xmp"))?;
    std::fs::remove_file(photos.join("b.arw"))?;
    cat.read_metadata_from_files(&ids[..2])?;
    assert_eq!((regions(&cat, ids[0])?, regions(&cat, ids[1])?), (0, 1));
    Ok(())
}

/// A name typed for a face once suggested by a region the file no longer has binds
/// as any name typed: under *People*, not to the photo's top-level keyword.
#[test]
fn a_region_removed_no_longer_binds_its_name() -> Result<()> {
    use crate::xmp::regions::Region;
    let (_dir, mut cat, ids) = catalog()?;
    cat.add_keywords(&[ids[0]], &[vec!["Pierre".into()]])?;
    let region = Region {
        name: "Pierre".into(),
        area: [0.5, 0.5, 0.2, 0.2],
    };
    cat.db
        .write(|w| super::people::import_regions(w, ids[0], super::people::MWG, &[region], true))?;
    let mut s = scan(ids[0], 1, vec![face(0.4, 0.4)]);
    s.faces[0].bbox = [0.4, 0.4, 0.2, 0.2];
    let saved = cat.save_face_scans(&[s])?;
    assert!(
        cat.faces_named_elsewhere(MODEL)?
            .contains_key(&saved.added[0])
    );
    // Read Metadata from Files found the region gone.
    cat.db
        .write(|w| super::people::import_regions(w, ids[0], super::people::MWG, &[], true))?;
    assert!(cat.faces_named_elsewhere(MODEL)?.is_empty());
    cat.name_faces(&saved.added, "Pierre")?;
    let mut names = keywords_of(&cat, ids[0])?;
    names.sort();
    assert_eq!(names, ["Pierre", "Pierre < People"]);
    Ok(())
}

/// Removing a person leaves their keyword on their photos' virtual copies as the
/// user's too: once Set Copy as Master moved the faces to a copy, naming someone of
/// that name there again and unnaming them leaves it. Undo of the removal puts back
/// that naming gave it, on the copy too, so unnaming then takes it back.
#[test]
fn a_keyword_a_removed_person_left_on_a_virtual_copy_is_the_users() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let copy = cat.create_virtual_copy(ids[0])?;
    cat.delete_person(ann)?;
    cat.set_copy_as_master(copy)?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);

    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let copy = cat.create_virtual_copy(ids[0])?;
    let removed = cat.delete_person(ann)?;
    // Undone, redone and undone again: as naming gave it, on the copy too.
    cat.restore_people(&removed.before)?;
    cat.restore_people(&removed.after)?;
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);
    cat.restore_people(&removed.before)?;
    cat.set_copy_as_master(copy)?;
    cat.unname_faces(&saved.added)?;
    assert!(keywords_of(&cat, copy)?.is_empty());
    Ok(())
}

/// Undoing Remove Person once the master's faces were found again since leaves its
/// virtual copy as it leaves the master: the keyword the removal made the user's
/// stays theirs on both.
#[test]
fn undoing_a_removal_after_a_rescan_leaves_the_copy_as_its_master() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let copy = cat.create_virtual_copy(ids[0])?;
    let removed = cat.delete_person(ann)?;
    // The master is scanned again: its face is replaced by one elsewhere.
    cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.6, 0.9)])])?;
    cat.restore_people(&removed.before)?;
    for photo in [ids[0], copy] {
        assert_eq!(
            count(
                &cat,
                &format!("SELECT count(*) FROM face_keywords WHERE photo={}", photo.0)
            )?,
            0,
            "naming's record is back on {photo:?}"
        );
        assert_eq!(keywords_of(&cat, photo)?, ["Ann < People"]);
    }
    Ok(())
}

/// Undoing a person's rename once their faces are gone (all face data deleted, or
/// the person removed) doesn't put back that naming gave the keyword: it is the
/// user's then, and naming someone of that name and unnaming them leaves it. While
/// the person is there, a virtual copy's keyword stays as naming gave it.
#[test]
fn undoing_a_rename_once_the_person_is_gone_leaves_the_keyword_the_users() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    let copy = cat.create_virtual_copy(ids[0])?;
    let keyword = cat.people(MODEL)?[0].keyword;
    let renamed = cat.rename_keyword(keyword, "Anne")?;
    cat.restore_keywords(&renamed.before)?;
    assert_eq!(count(&cat, "SELECT count(*) FROM face_keywords")?, 2);
    let renamed = cat.rename_keyword(keyword, "Anne")?;
    cat.delete_face_data()?;
    cat.restore_keywords(&renamed.before)?;
    assert_eq!(count(&cat, "SELECT count(*) FROM face_keywords")?, 0);
    assert_eq!(keywords_of(&cat, copy)?, ["Ann < People"]);

    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat.people(MODEL)?[0].keyword;
    let renamed = cat.rename_keyword(keyword, "Anne")?;
    cat.delete_person(ann)?;
    cat.restore_keywords(&renamed.before)?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.unname_faces(&saved.added)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// Once a person's keyword is back (Undo of its deletion), their faces keep no group
/// grouping gave them while they were nobody's, removed or not.
#[test]
fn a_person_back_from_a_keyword_deletion_keeps_no_group() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    let keyword = cat.people(MODEL)?[0].keyword;
    let deleted = cat.delete_keywords(&[keyword])?;
    let known: BTreeSet<FaceId> = saved.added.iter().copied().collect();
    let groups: BTreeMap<FaceId, i64> = saved.added.iter().map(|f| (*f, 7)).collect();
    cat.save_face_grouping(MODEL, &known, &groups, &BTreeMap::new())?;
    cat.restore_keywords(&deleted.before)?;
    let face = &cat.faces_shown(MODEL)?[0];
    assert_eq!((face.state, face.cluster), (FaceState::Confirmed, None));
    assert_eq!(cat.faces_shown(MODEL)?[1].cluster, Some(7));
    cat.delete_person(ann)?;
    let face = &cat.faces_shown(MODEL)?[0];
    assert_eq!((face.state, face.cluster), (FaceState::Unnamed, None));
    Ok(())
}

/// An Undo that brings back a person by taking over whoever their keyword names
/// since says so: faces and rejections outside the change became theirs, so what
/// holds every face (grouping) reads them again. An Undo that takes no one over
/// says it didn't.
#[test]
fn an_undo_that_takes_someone_over_says_so() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    let removed = cat.delete_person(ann)?;
    let (_again, named) = cat.name_faces(&saved.added[1..], "Ann")?;
    cat.save_face_scans(&[scan(ids[1], 2, vec![face(0.11, 0.2)])])?;
    assert!(!cat.restore_people(&named.before)?.took_over);
    assert!(cat.restore_people(&removed.before)?.took_over);
    assert!(!cat.restore_people(&removed.after)?.took_over);
    Ok(())
}

/// What an export reads is read in one snapshot: the same records, UUIDs, people's
/// keywords, keyword tree and named faces the separate reads give, so a change on
/// another connection between them (Synchronize Folder) can't pair one photo's
/// keywords with another state's people.
#[test]
fn an_export_reads_its_photos_and_people_together() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    let as_text = |v: &dyn std::fmt::Debug| format!("{v:?}");
    let regions = cat.export_read(&ids, PeopleInExport::AsRegions(MODEL))?;
    assert_eq!(
        as_text(&regions.records),
        as_text(&cat.photo_records(&ids)?)
    );
    assert_eq!(regions.uuids, cat.photo_uuids(&ids)?);
    let named: Vec<NamedFaces> = ids
        .iter()
        .map(|id| cat.named_faces(*id, MODEL))
        .collect::<Result<_>>()?;
    assert_eq!(regions.named_faces, named);
    assert_eq!(regions.named_faces[0].faces.len(), 1);
    assert!(regions.person_keywords.is_empty() && regions.keyword_tree.is_empty());
    let left_out = cat.export_read(&ids, PeopleInExport::LeftOut)?;
    assert_eq!(left_out.person_keywords, cat.person_keywords()?);
    assert!(!left_out.person_keywords.is_empty());
    assert_eq!(left_out.keyword_tree, cat.keyword_tree()?);
    assert!(left_out.named_faces.is_empty());
    Ok(())
}

/// Naming, unnaming and their Undo change a photo's keywords, so with automatic XMP
/// sidecars on they queue its sidecar as any keyword change does: a name given here
/// otherwise never reaches the file, and one taken back stays in it.
#[test]
fn naming_and_unnaming_queue_the_photos_sidecar() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    let queued = |cat: &mut Catalog| -> Result<Vec<PhotoId>> {
        let pending = cat.pending_sidecars()?;
        for (photo, seq) in &pending {
            cat.complete_sidecar_write(*photo, *seq)?;
        }
        Ok(pending.into_iter().map(|(p, _)| p).collect())
    };
    queued(&mut cat)?;
    let (_, named) = cat.name_faces(&saved.added, "Ann")?;
    assert_eq!(queued(&mut cat)?, [ids[0]], "named");
    cat.restore_people(&named.before)?;
    assert_eq!(queued(&mut cat)?, [ids[0]], "undone");
    cat.restore_people(&named.after)?;
    assert_eq!(queued(&mut cat)?, [ids[0]], "redone");
    cat.unname_faces(&saved.added)?;
    assert_eq!(queued(&mut cat)?, [ids[0]], "unnamed");
    Ok(())
}

/// A change of people that changes no photo's keywords queues no sidecar, nor does its
/// Undo: the write would make a sidecar beside a photo that has none, or put back
/// keywords another application changed in one, for nothing.
#[test]
fn people_changes_that_change_no_keyword_queue_no_sidecar() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.4, 0.4)]),
        scan(ids[1], 1, vec![face(0.4, 0.4)]),
    ])?;
    let (ann, _) = cat.name_faces(&saved.added[..1], "Ann")?;
    // The second photo has Ann's keyword by hand.
    cat.add_keywords(&[ids[1]], &[vec!["People".into(), "Ann".into()]])?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    for (photo, seq) in cat.pending_sidecars()? {
        cat.complete_sidecar_write(photo, seq)?;
    }
    let check = |cat: &mut Catalog, what: &str, change: PeopleChange| -> Result<()> {
        assert!(cat.pending_sidecars()?.is_empty(), "{what}");
        cat.restore_people(&change.before)?;
        assert!(cat.pending_sidecars()?.is_empty(), "{what}, undone");
        cat.restore_people(&change.after)?;
        assert!(cat.pending_sidecars()?.is_empty(), "{what}, redone");
        cat.restore_people(&change.before)?;
        Ok(())
    };
    let rejected = cat.reject_faces(&saved.added[1..], ann)?;
    check(&mut cat, "rejected", rejected)?;
    let (_, named) = cat.name_faces(&saved.added[1..], "Ann")?;
    check(&mut cat, "named where the keyword is the user's", named)?;
    let removed = cat.delete_person(ann)?;
    check(&mut cat, "person removed, keywords left", removed)?;
    Ok(())
}

/// Read Metadata from Files on a photo whose file says the name naming gave (as its own
/// sidecar does) leaves the keyword naming's to take back: unnaming the face still takes
/// it off. A keyword the file doesn't have goes.
#[test]
fn reading_a_name_back_from_the_file_leaves_it_namings() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.4, 0.4)])])?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.add_keywords(&[ids[0]], &[vec!["Gone".into()]])?;
    let read = crate::xmp::descriptive::Read {
        keywords: Some(vec![
            vec!["People".into(), "Ann".into()],
            vec!["Trip".into()],
        ]),
        ..Default::default()
    };
    cat.db.write(|w| {
        super::sidecar::apply(w, ids[0], &read.clone().into(), Merge::Overwrite, true)
    })?;
    let names = |cat: &Catalog| -> Result<BTreeSet<String>> {
        Ok(cat.photo_records(&ids[..1])?[0]
            .keywords
            .iter()
            .map(|k| k.path.join("|"))
            .collect())
    };
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(names(&cat)?, set(&["People|Ann", "Trip"]));
    cat.unname_faces(&saved.added)?;
    assert_eq!(names(&cat)?, set(&["Trip"]));
    Ok(())
}

/// A rescan that finds nothing where the only face named Ann was takes the keyword
/// naming gave the photo away, as unnaming the face would. One the user gave by hand,
/// or one another face of Ann's on the photo still gives, stays.
#[test]
fn a_rescan_that_loses_a_persons_last_face_takes_their_keyword_away() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    cat.add_keywords(&[ids[1]], &[vec!["People".into(), "Ann".into()]])?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
        scan(ids[2], 1, vec![face(0.1, 0.2), face(0.6, 0.2)]),
    ])?;
    cat.name_faces(&saved.added, "Ann")?;
    cat.save_face_scans(&[
        scan(ids[0], 2, vec![face(0.6, 0.8)]),
        scan(ids[1], 2, vec![face(0.6, 0.8)]),
        scan(ids[2], 2, vec![face(0.61, 0.2)]),
    ])?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    assert_eq!(keywords_of(&cat, ids[1])?, ["Ann < People"]);
    assert_eq!(keywords_of(&cat, ids[2])?, ["Ann < People"]);
    Ok(())
}

/// Undo of a naming in one window, after another window named a second face of the
/// same photo as the same person: the second face is still Ann's, so the photo keeps
/// her keyword. With no such face, Undo takes it away.
#[test]
fn undoing_a_name_keeps_the_keyword_another_confirmed_face_gives() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2), face(0.6, 0.8)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let [first, second, alone] = saved.added[..] else {
        panic!("three faces")
    };
    let (ann, change) = cat.name_faces(&[first, alone], "Ann")?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.confirm_faces(&[second], ann)?;
    cat.restore_people(&change.before)?;
    let faces = cat.faces(MODEL)?;
    let state = |id| faces.iter().find(|f| f.id == id).map(|f| f.state);
    assert_eq!(state(first), Some(FaceState::Unnamed));
    assert_eq!(state(second), Some(FaceState::Confirmed));
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    assert!(keywords_of(&cat, ids[1])?.is_empty());
    // Unnamed later, the second face takes the keyword with it: naming gave it.
    cat.unname_faces(&[second])?;
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    Ok(())
}

/// Undo keeps a person keyword only where the photo still had it: one the user took
/// off by hand before unnaming the face is not put back by undoing the unnaming.
#[test]
fn undoing_an_unnaming_puts_back_no_keyword_taken_off_by_hand() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, _) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat
        .people(MODEL)?
        .iter()
        .find(|p| p.id == ann)
        .context("Ann")?
        .keyword;
    cat.remove_keyword(&[ids[0]], keyword)?;
    let unnamed = cat.unname_faces(&saved.added)?;
    cat.restore_people(&unnamed.before)?;
    let faces = cat.faces(MODEL)?;
    assert_eq!(faces[0].state, FaceState::Confirmed);
    assert!(keywords_of(&cat, ids[0])?.is_empty());
    Ok(())
}

/// Undoing a naming leaves a keyword given back by hand since (in another window,
/// say): Undo takes away only what naming gave.
#[test]
fn undoing_a_naming_keeps_a_keyword_given_back_by_hand() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let saved = cat.save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?;
    let (ann, change) = cat.name_faces(&saved.added, "Ann")?;
    let keyword = cat
        .people(MODEL)?
        .iter()
        .find(|p| p.id == ann)
        .context("Ann")?
        .keyword;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.remove_keyword(&[ids[0]], keyword)?;
    other.add_keyword(&[ids[0]], keyword)?;
    cat.restore_people(&change.before)?;
    assert_eq!(cat.faces(MODEL)?[0].state, FaceState::Unnamed);
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    Ok(())
}

/// An Undo that leaves a photo's keywords as they were (another window's
/// confirmation keeps the keyword) queues no sidecar for it.
#[test]
fn an_undo_that_keeps_a_photos_keywords_queues_no_sidecar_for_it() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    let saved = cat.save_face_scans(&[
        scan(ids[0], 1, vec![face(0.1, 0.2), face(0.6, 0.8)]),
        scan(ids[1], 1, vec![face(0.1, 0.2)]),
    ])?;
    let [first, second, alone] = saved.added[..] else {
        panic!("three faces")
    };
    let (ann, change) = cat.name_faces(&[first, alone], "Ann")?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.confirm_faces(&[second], ann)?;
    for (photo, seq) in cat.pending_sidecars()? {
        cat.complete_sidecar_write(photo, seq)?;
    }
    cat.restore_people(&change.before)?;
    assert_eq!(keywords_of(&cat, ids[0])?, ["Ann < People"]);
    let queued: Vec<PhotoId> = cat
        .pending_sidecars()?
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert_eq!(queued, [ids[1]]);
    Ok(())
}

/// Naming faces a rescan replaced meanwhile makes nobody: no person and no keyword
/// for a name no face has. Of faces some of which are still there, those are named.
#[test]
fn naming_only_faces_gone_meanwhile_makes_no_person() -> Result<()> {
    let (_dir, mut cat, ids) = catalog()?;
    let gone = cat
        .save_face_scans(&[scan(ids[0], 1, vec![face(0.1, 0.2)])])?
        .added;
    let kept = cat
        .save_face_scans(&[scan(ids[1], 1, vec![face(0.1, 0.2)])])?
        .added;
    cat.save_face_scans(&[scan(ids[0], 2, vec![face(0.6, 0.8)])])?;
    let refused = cat.name_faces(&gone, "Zed").unwrap_err();
    assert!(refused.is::<FacesChanged>(), "{refused:#}");
    assert!(cat.people(MODEL)?.is_empty());
    assert_eq!(count(&cat, "SELECT count(*) FROM people")?, 0);
    assert!(!cat.keyword_list()?.iter().any(|k| k.name == "Zed"));
    let (zed, _) = cat.name_faces(&[gone[0], kept[0]], "Zed")?;
    let faces = cat.faces(MODEL)?;
    let named = faces.iter().find(|f| f.id == kept[0]).context("face")?;
    assert_eq!(named.person, Some(zed));
    assert_eq!(keywords_of(&cat, ids[1])?, ["Zed < People"]);
    Ok(())
}

/// A scan started before all face data was deleted in another window, and saved after
/// finding people was turned on again there, keeps nothing: its faces would come back
/// with the data the user deleted. A scan started since saves as any other.
#[test]
fn a_scan_from_before_face_data_was_deleted_keeps_nothing() -> Result<()> {
    let (dir, mut cat, ids) = catalog()?;
    let started = cat.face_data_deletions()?;
    let mut other = Catalog::open(dir.path().join("Photos.rawmakase"))?;
    other.delete_face_data()?;
    other.set_finds_people(true)?;
    let stale = cat.save_face_scans_since(&[scan(ids[0], 1, vec![face(0.1, 0.2)])], started)?;
    assert!(stale.off && stale.added.is_empty());
    assert_eq!(count(&cat, "SELECT count(*) FROM faces")?, 0);
    assert_eq!(count(&cat, "SELECT count(*) FROM face_scans")?, 0);
    let started = cat.face_data_deletions()?;
    let saved = cat.save_face_scans_since(&[scan(ids[0], 1, vec![face(0.1, 0.2)])], started)?;
    assert!(!saved.off && saved.added.len() == 1);
    Ok(())
}
