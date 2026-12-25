//! Import Photos (#806): planning, naming, families, duplicates, Import #,
//! refused drives, Add Folder and Synchronize meanwhile, and whatever a
//! fault or a crash leaves at each step, with recovery after it.
use super::disk::Disk;
use super::import::{self, ImportState, Role};
use super::journal::{self, ItemState, Kind, MemberState, Subject};
use super::tests::{Fault, Faulty, Fx, NoTrash, Op, bytes, crashes, fixture};
use super::*;
use crate::catalog::Catalog;
use crate::catalog::NewPhotoDefaults;
use crate::export_settings::{NameFields, NameTemplate, Naming, TokenTemplate};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A card's folder, `card/DCIM/100FUJI`, beside the catalog, holding
/// `files`.
fn card(fx: &Fx, files: &[&str]) -> PathBuf {
    let dir = fx
        .dir
        .path()
        .canonicalize()
        .unwrap()
        .join("card/DCIM/100FUJI");
    std::fs::create_dir_all(&dir).unwrap();
    for f in files {
        std::fs::write(dir.join(f), bytes(f)).unwrap();
    }
    dir
}

/// `path` as the scan reads it, taken at `captured`.
fn source(path: &Path, captured: Option<&str>) -> ImportSource {
    ImportSource {
        file: scan_file(path).unwrap(),
        companions: import_companions(path)
            .unwrap()
            .iter()
            .map(|c| scan_file(c).unwrap())
            .collect(),
        sidecars: Vec::new(),
        captured: captured.map(Into::into),
        modified: None,
        fields: NameFields::default(),
    }
}

/// An import of `sources` (from the folder of the first) into
/// `destination`, organised as `organize`, keeping names and leaving the
/// suspected duplicates out.
fn request(destination: &Path, sources: Vec<ImportSource>, organize: Organize) -> ImportRequest {
    let source = sources
        .first()
        .map(|s| s.file.path.parent().unwrap().to_path_buf())
        .unwrap_or_default();
    ImportRequest {
        sources,
        source,
        destination: destination.to_path_buf(),
        subfolder: String::new(),
        organize,
        naming: None,
        shoot_name: String::new(),
        extensions: ExtensionCase::LeaveAsIs,
        choices: Vec::new(),
        defaults: NewPhotoDefaults::default(),
        apply: ImportMetadata::default(),
        skip_duplicates: true,
    }
}

fn into_one() -> Organize {
    Organize::IntoOneFolder
}

/// Plans `request` and runs it as planned on `disk`.
fn import_on(fx: &mut Fx, request: &ImportRequest, disk: &dyn Disk) -> ImportOutcome {
    let plan = import::plan_with(&fx.cat, disk, request).unwrap();
    import::execute_on(&mut fx.cat, request, &plan, &NoTrash, Cancel::NEVER, disk).unwrap()
}

fn ran(outcome: ImportOutcome) -> (Vec<PhotoId>, Vec<(PathBuf, String)>) {
    match outcome {
        ImportOutcome::Ran {
            imported, skipped, ..
        } => (imported, skipped),
        ImportOutcome::Changed(plan) => panic!("changed: {plan:?}"),
        ImportOutcome::Unread { error, .. } => panic!("unread: {error}"),
    }
}

/// The import items journalled, by role: photo items, then finish items.
fn items(fx: &Fx) -> (Vec<journal::Item>, Vec<journal::Item>) {
    let all: Vec<journal::Item> = journal::unresolved_anywhere(&fx.cat.db)
        .unwrap()
        .into_iter()
        .chain(
            fx.cat
                .db_for_tests()
                .prepare("SELECT DISTINCT batch FROM file_operations WHERE kind='import_copy'")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .flat_map(|b| journal::of_batch(&fx.cat.db, &b.unwrap()).unwrap()),
        )
        .filter(|i| i.kind == Kind::ImportCopy)
        .collect();
    let mut seen = HashSet::new();
    let all: Vec<_> = all.into_iter().filter(|i| seen.insert(i.id)).collect();
    all.into_iter().partition(|i| {
        matches!(
            &i.subject,
            Subject::Import(ImportState {
                role: Role::Photos { .. },
                ..
            })
        )
    })
}

fn counter(fx: &Fx) -> Option<i64> {
    fx.cat
        .db_for_tests()
        .query_row(
            "SELECT value FROM catalog_counters WHERE name='import_number'",
            [],
            |r| r.get(0),
        )
        .ok()
}

fn path_of(fx: &Fx, id: PhotoId) -> PathBuf {
    fx.cat
        .photos()
        .unwrap()
        .into_iter()
        .find(|p| p.id == id)
        .unwrap()
        .path
}

#[test]
fn a_card_is_imported_by_date_and_added_as_add_folder_adds() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.JPG", "DSCF0003.RAF"]);
    let before = std::fs::read(dir.join("DSCF0001.RAF"))?;
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&dir.join("DSCF0002.JPG"), Some("2024-05-02T09:00:00.000")),
            source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000")),
            // No capture time: dated by its file's modification time, as
            // Lightroom dates it.
            ImportSource {
                modified: Some("2024-06-01T12:00:00.000".into()),
                ..source(&dir.join("DSCF0003.RAF"), None)
            },
        ],
        Organize::ByDate(DateFolders::YearThenDate),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert!(plan.can_run(), "{plan:?}");
    assert_eq!(plan.number, 1);
    // In date order; folders outermost first.
    let to: Vec<PathBuf> = plan
        .photos
        .iter()
        .map(|p| p.destination.clone().unwrap())
        .collect();
    assert_eq!(
        to,
        [
            library.join("2024/2024-05-01/DSCF0001.RAF"),
            library.join("2024/2024-05-02/DSCF0002.JPG"),
            library.join("2024/2024-06-01/DSCF0003.RAF"),
        ]
    );
    assert_eq!(
        plan.folders,
        [
            library.join("2024"),
            library.join("2024/2024-05-01"),
            library.join("2024/2024-05-02"),
            library.join("2024/2024-06-01"),
        ]
    );
    let (imported, skipped) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(imported.len(), 3);
    // The copies, byte for byte; the card as it was.
    assert_eq!(std::fs::read(&to[0])?, before);
    assert_eq!(std::fs::read(dir.join("DSCF0001.RAF"))?, before);
    for (id, path) in imported.iter().zip(&to) {
        assert_eq!(&path_of(&fx, *id), path);
    }
    // What each was on the card, for duplicates and Original filename.
    assert_eq!(
        fx.cat.import_facts(imported[0])?,
        Some((
            "DSCF0001.RAF".into(),
            Some("2024-05-01T10:00:00.000".into()),
            Some(before.len() as i64),
            // Still read in the background, for the camera's GPS.
            false
        ))
    );
    // Its capture time is the photo's from the start all the same.
    let added = fx.cat.photos_of(&imported)?;
    let captured = |id| added.iter().find(|p| p.id == id).unwrap().captured.clone();
    assert_eq!(captured(imported[0]), "2024-05-01T10:00:00.000");
    assert_eq!(captured(imported[2]), "");
    let unread = fx.cat.photos_to_read_exif_capture()?;
    assert!(
        imported.iter().all(|id| unread.contains(id)),
        "each is read for its location: {unread:?}"
    );
    assert_eq!(fx.cat.import_facts(imported[2])?.unwrap().1, None);
    // Previous Import, as an import batch of its own.
    let mut previous = fx.cat.previous_import()?;
    previous.sort();
    assert_eq!(previous, imported);
    let kind: String = fx.cat.db_for_tests().query_row(
        "SELECT kind FROM import_batches ORDER BY id DESC LIMIT 1",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(kind, "copy");
    // Every item done; nothing hidden left behind.
    let (photos, finish) = items(&fx);
    assert!(photos.iter().all(|i| i.state == ItemState::Done));
    assert_eq!(finish.len(), 1);
    assert_eq!(finish[0].state, ItemState::Done);
    assert!(!fx.files().keys().any(|k| k.ends_with(".rawmakase-part")));
    assert_eq!(counter(&fx), Some(1));
    Ok(())
}

#[test]
fn names_come_from_the_template_and_a_taken_name_gets_the_next_stem() -> Result<()> {
    let mut fx = fixture(&["imports/Trip-1.RAF"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0001.xmp", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    let mut request = request(
        &library,
        vec![
            source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000")),
            source(&dir.join("DSCF0002.RAF"), Some("2024-05-01T10:00:01.000")),
        ],
        into_one(),
    );
    request.naming = Some(NameTemplate {
        naming: Naming::Filename,
        text: String::new(),
        start: 1,
        padding: 1,
        tokens: Some(TokenTemplate::parse(
            "Trip-{{naming_importNumber_1Digit}}{{image_originalName}}",
        )),
    });
    // Trip-1DSCF0001: free. Then the same with a taken name: the bundle,
    // sidecar and all, takes the next stem.
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("Trip-1DSCF0001.RAF").as_path())
    );
    assert_eq!(
        plan.photos[0].companions,
        [library.join("Trip-1DSCF0001.xmp")]
    );
    std::fs::write(library.join("Trip-1DSCF0001.xmp"), b"someone else's")?;
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("Trip-1DSCF0001-2.RAF").as_path())
    );
    assert_eq!(
        plan.photos[0].companions,
        [library.join("Trip-1DSCF0001-2.xmp")]
    );
    let (imported, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(imported.len(), 2);
    assert_eq!(
        std::fs::read(library.join("Trip-1DSCF0001.xmp"))?,
        b"someone else's"
    );
    assert_eq!(
        std::fs::read(library.join("Trip-1DSCF0001-2.xmp"))?,
        bytes("DSCF0001.xmp")
    );
    Ok(())
}

#[test]
fn photos_reading_one_sidecar_under_one_stem_are_one_family() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.NEF", "A.DNG", "A.xmp"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&dir.join("A.NEF"), None),
            source(&dir.join("A.DNG"), None),
        ],
        into_one(),
    );
    let (imported, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(imported.len(), 2);
    // One item: the sidecar copied once, read by both.
    let (photos, _) = items(&fx);
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0].members.len(), 3);
    assert_eq!(std::fs::read(library.join("A.xmp"))?, bytes("A.xmp"));
    Ok(())
}

#[test]
fn one_folder_s_sidecar_isn_t_another_s_and_is_suffixed() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let base = fx.dir.path().canonicalize()?.join("card");
    for d in ["one", "two"] {
        std::fs::create_dir_all(base.join(d))?;
        for f in ["A.NEF", "A.xmp"] {
            std::fs::write(base.join(d).join(f), bytes(&format!("{d}{f}")))?;
        }
    }
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&base.join("one/A.NEF"), Some("2024-01-01T00:00:00.000")),
            source(&base.join("two/A.NEF"), Some("2024-01-02T00:00:00.000")),
        ],
        into_one(),
    );
    let (imported, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(imported.len(), 2);
    assert_eq!(std::fs::read(library.join("A.xmp"))?, bytes("oneA.xmp"));
    assert_eq!(std::fs::read(library.join("A-2.xmp"))?, bytes("twoA.xmp"));
    assert_eq!(std::fs::read(library.join("A-2.NEF"))?, bytes("twoA.NEF"));
    Ok(())
}

#[test]
fn a_card_imported_again_is_suspected_duplicates() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let sources = || {
        vec![
            source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000")),
            source(&dir.join("DSCF0002.RAF"), None),
        ]
    };
    ran(import_on(
        &mut fx,
        &request(&library, sources(), into_one()),
        &Faulty::default(),
    ));
    // The same files again, wherever the first copies are now.
    assert_eq!(
        suspected_duplicates(&fx.cat, &sources())?,
        [Some(Duplicate::InCatalog), Some(Duplicate::NameAndSize)]
    );
    let mut again = request(&library, sources(), into_one());
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &again)?;
    assert!(plan.photos.iter().all(|p| p.destination.is_none()));
    assert!(!plan.can_run());
    // Without Don't Import Suspected Duplicates none is looked for: both
    // imported, under the next free names.
    again.skip_duplicates = false;
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &again)?;
    assert!(plan.photos.iter().all(|p| p.duplicate.is_none()));
    let (imported, skipped) = ran(import_on(&mut fx, &again, &Faulty::default()));
    assert_eq!(imported.len(), 2);
    assert_eq!(path_of(&fx, imported[0]), library.join("DSCF0001-2.RAF"));
    assert!(skipped.is_empty(), "{skipped:?}");
    // Within one scan, the second of two alike.
    let copy = fx.dir.path().canonicalize()?.join("other/DSCF0009.RAF");
    std::fs::create_dir_all(copy.parent().unwrap())?;
    std::fs::write(&copy, bytes("DSCF0009.RAF"))?;
    std::fs::write(dir.join("DSCF0009.RAF"), bytes("DSCF0009.RAF"))?;
    assert_eq!(
        suspected_duplicates(
            &fx.cat,
            &[source(&copy, None), source(&dir.join("DSCF0009.RAF"), None)]
        )?,
        [None, Some(Duplicate::InImport)]
    );
    Ok(())
}

#[test]
fn a_photo_added_from_a_folder_is_a_duplicate_by_its_facts() -> Result<()> {
    let fx = fixture(&["DSCF0001.RAF"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    // Added by Add Folder: name and size known, its EXIF date not read yet.
    assert_eq!(
        suspected_duplicates(
            &fx.cat,
            &[source(
                &dir.join("DSCF0001.RAF"),
                Some("2024-05-01T10:00:00.000")
            )]
        )?,
        [Some(Duplicate::NameAndSize)]
    );
    // Read, it is matched by its date too.
    let id = fx.photo("DSCF0001.RAF");
    let mut cat = Catalog::open(&fx.catalog)?;
    cat.record_capture_reads(&[(id, Some("2024-05-01T10:00:00.000".into()))], &[])?;
    assert_eq!(
        suspected_duplicates(
            &cat,
            &[source(
                &dir.join("DSCF0001.RAF"),
                Some("2024-05-01T10:00:00.000")
            )]
        )?,
        [Some(Duplicate::InCatalog)]
    );
    assert_eq!(
        suspected_duplicates(
            &cat,
            &[source(
                &dir.join("DSCF0001.RAF"),
                Some("2024-05-01T10:00:09.000")
            )]
        )?,
        [None]
    );
    // An older catalog's photo, without facts: its name and checksum size.
    cat.db_for_tests()
        .execute("DELETE FROM photo_import_facts", [])?;
    assert_eq!(
        suspected_duplicates(&cat, &[source(&dir.join("DSCF0001.RAF"), None)])?,
        [None],
        "no checksum read: no size to match"
    );
    Ok(())
}

#[test]
fn a_destination_that_can_t_name_copies_exclusively_is_refused() -> Result<()> {
    let fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.dir.path().canonicalize()?.join("exfat");
    std::fs::create_dir(&library)?;
    let mut disk = Faulty::default().elsewhere(&library);
    disk.names_only = vec![library.clone()];
    disk.no_exclusive_rename = true;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &disk, &request)?;
    assert!(plan.refused.as_ref().is_some_and(|r| r.contains("exFAT")));
    assert!(!plan.can_run());
    Ok(())
}

#[test]
fn a_new_root_is_added_for_a_destination_the_catalog_has_none_of() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.dir.path().canonicalize()?.join("library");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(
            &dir.join("DSCF0001.RAF"),
            Some("2024-05-01T10:00:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    let (imported, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(
        path_of(&fx, imported[0]),
        library.join("2024-05-01/DSCF0001.RAF")
    );
    let roots: i64 = fx
        .cat
        .db_for_tests()
        .query_row("SELECT count(*) FROM roots", [], |r| r.get(0))?;
    assert_eq!(roots, 2);
    // A run that adds nothing leaves no root behind.
    let empty = fx.dir.path().canonicalize()?.join("empty");
    std::fs::create_dir(&empty)?;
    std::fs::write(dir.join("DSCF0002.RAF"), bytes("DSCF0002.RAF"))?;
    let request = self::request(
        &empty,
        vec![source(&dir.join("DSCF0002.RAF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    let disk = Faulty::at(Op::Copy, 0, Fault::Fail);
    let outcome = import::execute_on(&mut fx.cat, &request, &plan, &NoTrash, Cancel::NEVER, &disk)?;
    assert!(ran(outcome).0.is_empty());
    let roots: i64 = fx
        .cat
        .db_for_tests()
        .query_row("SELECT count(*) FROM roots", [], |r| r.get(0))?;
    assert_eq!(roots, 2);
    Ok(())
}

#[test]
fn import_number_is_reserved_once_and_a_changed_plan_is_asked_again() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.RAF", "A.xmp", "B.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    // The sidecar copied, the photo's copy failing: Import # 1 was
    // reserved before the first copy, and stays taken.
    let first = request(&library, vec![source(&dir.join("A.RAF"), None)], into_one());
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &first)?;
    let disk = Faulty::at(Op::Copy, 1, Fault::Fail);
    let outcome = import::execute_on(&mut fx.cat, &first, &plan, &NoTrash, Cancel::NEVER, &disk)?;
    let (imported, skipped) = ran(outcome);
    assert!(imported.is_empty());
    assert_eq!(skipped.len(), 1);
    // The sidecar written whole is kept, for the user: Keep as Is only.
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NeedsRecovery);
    assert_eq!(photos[0].members[0].state, MemberState::Copied);
    assert!(library.join("A.xmp").exists());
    let recovery = fx.recover(&Faulty::default());
    assert_eq!(recovery.unfinished.len(), 1);
    assert_eq!(recovery.unfinished[0].choices, [Resolution::Keep]);
    assert!(matches!(
        recover::resolve_with(
            &mut fx.cat,
            recovery.unfinished[0].operation,
            Resolution::PutBack,
            &Faulty::default(),
            &NoTrash
        ),
        Err(FileOpError::Unsupported(_))
    ));
    recover::resolve_with(
        &mut fx.cat,
        recovery.unfinished[0].operation,
        Resolution::Keep,
        &Faulty::default(),
        &NoTrash,
    )?;
    assert_eq!(counter(&fx), Some(1));
    // A plan made before another run took the next number is shown again.
    let second = request(&library, vec![source(&dir.join("B.RAF"), None)], into_one());
    let stale = import::plan_with(&fx.cat, &Faulty::default(), &second)?;
    assert_eq!(stale.number, 2);
    ran(import_on(&mut fx, &second, &Faulty::default()));
    assert_eq!(counter(&fx), Some(2));
    std::fs::write(dir.join("C.RAF"), bytes("C.RAF"))?;
    let third = request(&library, vec![source(&dir.join("C.RAF"), None)], into_one());
    let stale = ImportPlan {
        number: 2,
        ..import::plan_with(&fx.cat, &Faulty::default(), &third)?
    };
    let ImportOutcome::Changed(now) = import::execute_on(
        &mut fx.cat,
        &third,
        &stale,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?
    else {
        panic!("ran a plan that changed");
    };
    assert_eq!(now.number, 3);
    assert!(!library.join("C.RAF").exists());
    Ok(())
}

#[test]
fn a_source_changed_since_the_scan_is_skipped() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let file = dir.join("DSCF0001.RAF");
    let request = request(&library, vec![source(&file, None)], into_one());
    // Replaced with as many bytes and the same time, as a FAT card keeps
    // it: its first bytes tell it.
    let modified = std::fs::metadata(&file)?.modified()?;
    let mut other = bytes("DSCF0001.RAF");
    other[0] ^= 0xff;
    std::fs::write(&file, &other)?;
    std::fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(modified)?;
    let disk = Faulty {
        names_only: vec![dir],
        ..Faulty::default()
    };
    let (imported, skipped) = ran(import_on(&mut fx, &request, &disk));
    assert!(imported.is_empty());
    assert!(
        skipped[0].1.contains("changed since it was scanned"),
        "{skipped:?}"
    );
    assert!(!library.join("DSCF0001.RAF").exists());
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NoChange);
    Ok(())
}

#[test]
fn add_folder_and_synchronize_leave_out_what_an_import_is_copying() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&dir.join("DSCF0001.RAF"), None),
            source(&dir.join("DSCF0002.RAF"), None),
        ],
        into_one(),
    );
    // The first photo published, the process gone before its commit.
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    let disk = Faulty::at(Op::Rename, 0, Fault::CrashAfter);
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, &request, &plan, &NoTrash, Cancel::NEVER, &disk);
    }));
    fx.reopen();
    assert!(library.join("DSCF0001.RAF").exists());
    assert_eq!(import::reserved_paths(&fx.cat)?.len(), 2);
    // Synchronize finds the copy, and leaves it to the import.
    let added = fx
        .cat
        .import_folder(&fx.root, &NewPhotoDefaults::default(), &[])?;
    assert_eq!(added.added, 0);
    assert_eq!(added.importing, [library.join("DSCF0001.RAF")]);
    // A photo source reporting the copy is refused, and nothing is written.
    let before = fx.cat.previous_import()?;
    let refused = fx.cat.import_files(
        &library,
        &[library.join("DSCF0001.RAF")],
        &NewPhotoDefaults::default(),
        || true,
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("being imported")),
        "{refused:?}"
    );
    assert_eq!(fx.cat.previous_import()?, before);
    // Recovery finishes it with the import's own facts.
    let recovery = fx.recover(&Faulty::default());
    assert!(recovery.unfinished.is_empty(), "{recovery:?}");
    let (photos, finish) = items(&fx);
    assert!(
        photos.iter().all(|i| i.state == ItemState::Done),
        "{photos:?}"
    );
    assert_eq!(finish[0].state, ItemState::Done);
    let id = fx.photo("imports/DSCF0001.RAF");
    let kind: String = fx.cat.db_for_tests().query_row(
        "SELECT b.kind FROM photo_imports i JOIN import_batches b ON b.id=i.batch WHERE i.photo=?",
        [id.0],
        |r| r.get(0),
    )?;
    assert_eq!(kind, "copy", "the import added it, not Add Folder");
    assert!(fx.cat.previous_import()?.contains(&id));
    Ok(())
}

#[test]
fn a_photo_the_catalog_has_at_the_destination_already_is_left_as_it_is() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    let disk = Faulty::at(Op::Rename, 0, Fault::CrashAfter);
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, &request, &plan, &NoTrash, Cancel::NEVER, &disk);
    }));
    fx.reopen();
    // An older release (or another computer) added it meanwhile.
    let root = fx.root.clone();
    let other = fx.add_row(&root, "imports", "DSCF0001.RAF");
    let recovery = fx.recover(&Faulty::default());
    assert_eq!(recovery.unfinished.len(), 1);
    assert_eq!(recovery.unfinished[0].choices, [Resolution::Keep]);
    assert!(library.join("DSCF0001.RAF").exists());
    assert_eq!(
        fx.rows().get(&other).map(String::as_str),
        Some("imports/DSCF0001.RAF")
    );
    // Recovered again, it stays as it is; the run finishes without it.
    let again = fx.recover(&Faulty::default());
    assert_eq!(again.unfinished.len(), 1);
    let (_, finish) = items(&fx);
    assert_eq!(finish[0].state, ItemState::Done);
    Ok(())
}

#[test]
fn a_crash_at_any_copy_step_is_recovered_without_losing_a_copy() -> Result<()> {
    for op in [
        Op::CreateFile,
        Op::Copy,
        Op::SyncFile,
        Op::CopyTimes,
        Op::Hash,
        Op::Rename,
        Op::Sync,
    ] {
        for fault in [Fault::CrashBefore, Fault::CrashAfter] {
            for nth in 0..2 {
                let mut fx = fixture(&["keep.dng"]);
                let dir = card(&fx, &["A.RAF", "A.xmp"]);
                let library = fx.root.join("imports");
                std::fs::create_dir(&library)?;
                let request = request(&library, vec![source(&dir.join("A.RAF"), None)], into_one());
                let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
                let disk = Faulty::at(op, nth, fault);
                let crashed = crashes(|| {
                    let _ = import::execute_on(
                        &mut fx.cat,
                        &request,
                        &plan,
                        &NoTrash,
                        Cancel::NEVER,
                        &disk,
                    );
                });
                let case = format!("{op:?} #{nth} {fault:?}");
                fx.reopen();
                let first = fx.recover(&Faulty::default());
                let second = fx.recover(&Faulty::default());
                let (photos, finish) = items(&fx);
                // The card is never touched; whatever is left is decided
                // and stays decided.
                assert_eq!(std::fs::read(dir.join("A.RAF"))?, bytes("A.RAF"), "{case}");
                assert_eq!(first.unfinished.len(), second.unfinished.len(), "{case}");
                assert!(
                    finish.iter().all(|i| i.state == ItemState::Done),
                    "{case}: {finish:?}"
                );
                match photos[0].state {
                    // Recovery carries a run on from where it stopped.
                    ItemState::Done => {
                        assert_eq!(
                            std::fs::read(library.join("A.RAF"))?,
                            bytes("A.RAF"),
                            "{case}"
                        );
                        assert_eq!(
                            std::fs::read(library.join("A.xmp"))?,
                            bytes("A.xmp"),
                            "{case}"
                        );
                        fx.photo("imports/A.RAF");
                    }
                    ItemState::NoChange => {
                        assert!(!crashed || !library.join("A.RAF").exists(), "{case}")
                    }
                    state => panic!("{case}: {state:?}"),
                }
                // Only partial copies never written whole are ever removed;
                // none is left once decided.
                assert!(
                    !fx.files().keys().any(|k| k.ends_with(".rawmakase-part")),
                    "{case}: {:?}",
                    fx.files().keys().collect::<Vec<_>>()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_crash_after_the_last_commit_queues_burst_stacking_on_recovery() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    request.defaults = NewPhotoDefaults::default().with_options(crate::catalog::ImportOptions {
        stack_bursts: true,
        ..Default::default()
    });
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    // The photo committed; the run ends before its finish.
    fx.fail_journal_with(
        "BEFORE UPDATE OF state ON file_operations
         WHEN NEW.state='done' AND OLD.preconditions LIKE '%\"finish\"%'
         BEGIN SELECT RAISE(FAIL, 'gone'); END",
    );
    // The run says so, with the photo it added.
    let outcome = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    let ImportOutcome::Ran {
        imported, outcome, ..
    } = outcome
    else {
        panic!("not run");
    };
    assert_eq!(imported.len(), 1);
    assert!(outcome.stopped.is_some());
    fx.reopen();
    assert!(fx.cat.pending_burst_stacks()?.is_empty());
    let (_, finish) = items(&fx);
    assert_eq!(finish[0].state, ItemState::Planned);
    fx.recover(&Faulty::default());
    let pending = fx.cat.pending_burst_stacks()?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].photos, [fx.photo("imports/DSCF0001.RAF")]);
    Ok(())
}

#[test]
fn a_family_left_half_copied_is_finished_after_older_items_are_pruned() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.NEF", "A.DNG", "A.xmp", "B.NEF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&dir.join("B.NEF"), Some("2024-01-01T00:00:00.000")),
            source(&dir.join("A.NEF"), Some("2024-01-02T00:00:00.000")),
            source(&dir.join("A.DNG"), Some("2024-01-02T00:00:00.000")),
        ],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    // B done; the family's sidecar and first photo named, then the end.
    let disk = Faulty::at(Op::Rename, 2, Fault::CrashAfter);
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, &request, &plan, &NoTrash, Cancel::NEVER, &disk);
    }));
    fx.reopen();
    // B's item, finished, is forgotten as an old one would be.
    fx.cat.db_for_tests().execute(
        "UPDATE file_operations SET created_at='2000-01-01 00:00:00' WHERE state='done'",
        [],
    )?;
    recover::prune(&mut fx.cat)?;
    fx.recover(&Faulty::default());
    let (photos, finish) = items(&fx);
    assert!(
        photos.iter().all(|i| i.state == ItemState::Done),
        "{photos:?}"
    );
    assert_eq!(finish[0].state, ItemState::Done);
    for name in ["A.NEF", "A.DNG", "B.NEF"] {
        fx.photo(&format!("imports/{name}"));
    }
    Ok(())
}

#[test]
fn an_unfinished_import_is_one_older_releases_fail_closed_on() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    let disk = Faulty::at(Op::Copy, 0, Fault::CrashBefore);
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, &request, &plan, &NoTrash, Cancel::NEVER, &disk);
    }));
    fx.reopen();
    // The states an older release's unresolved query selects, of a kind it
    // can't read.
    let unresolved: Vec<(String, String)> = fx
        .cat
        .db_for_tests()
        .prepare(
            "SELECT kind, state FROM file_operations
             WHERE state IN ('planned', 'restoring', 'committed', 'needs_recovery')",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    assert!(!unresolved.is_empty());
    assert!(unresolved.iter().all(|(k, _)| k == "import_copy"));
    assert!("import_copy".parse::<Kind>().is_ok());
    Ok(())
}

#[test]
fn stopping_mid_copy_removes_the_partial_and_begins_nothing_more() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.RAF", "B.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![
            source(&dir.join("A.RAF"), Some("2024-01-01T00:00:00.000")),
            source(&dir.join("B.RAF"), Some("2024-01-02T00:00:00.000")),
        ],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    // Stop pressed as the first copy writes its first chunk.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk = Faulty {
        stop: Some(stop.clone()),
        ..Faulty::default()
    };
    let outcome = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::new(&stop),
        &disk,
    )?;
    let (imported, skipped) = ran(outcome);
    assert!(imported.is_empty());
    assert_eq!(skipped.len(), 2);
    let (photos, finish) = items(&fx);
    assert!(
        photos.iter().all(|i| i.state == ItemState::NoChange),
        "{photos:?}"
    );
    assert_eq!(finish[0].state, ItemState::Done);
    assert!(!fx.files().keys().any(|k| k.starts_with("trip/imports/")));
    // Its number stays taken.
    assert_eq!(counter(&fx), Some(1));
    Ok(())
}

/// Runs `request` as planned on `disk`, which crashes; then reopens.
fn crash_on(fx: &mut Fx, request: &ImportRequest, disk: &Faulty) {
    let plan = import::plan_with(&fx.cat, &Faulty::default(), request).unwrap();
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, request, &plan, &NoTrash, Cancel::NEVER, disk);
    }));
    fx.reopen();
}

#[test]
fn a_copy_changed_before_recovery_commits_is_not_added() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    // Every copy named; the catalog's transaction fails.
    fx.fail_journal_with("BEFORE INSERT ON photos BEGIN SELECT RAISE(FAIL, 'disk full'); END");
    let _ = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    fx.reopen();
    // Changed in place since, the same file object.
    let copy = library.join("DSCF0001.RAF");
    let mut bytes = std::fs::read(&copy)?;
    bytes[100] ^= 0xff;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&copy)?
        .write_all_at_start(&bytes)?;
    fx.recover(&Faulty::default());
    assert!(
        fx.cat.photos()?.iter().all(|p| p.path != copy),
        "a changed copy was added"
    );
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NeedsRecovery);
    Ok(())
}

/// Writes all of `bytes` from the start of a file, keeping its file object.
trait WriteAtStart {
    fn write_all_at_start(self, bytes: &[u8]) -> std::io::Result<()>;
}
impl WriteAtStart for std::fs::File {
    fn write_all_at_start(mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        self.write_all(bytes)?;
        self.sync_all()
    }
}

#[test]
fn a_copy_written_whole_before_a_crash_gets_its_time_before_it_is_named() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let file = dir.join("DSCF0001.RAF");
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    std::fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(old)?;
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(&library, vec![source(&file, None)], into_one());
    // Its bytes written and journalled; not synced, nor given its time.
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::SyncFile, 0, Fault::CrashBefore),
    );
    fx.recover(&Faulty::default());
    let copy = library.join("DSCF0001.RAF");
    assert_eq!(std::fs::metadata(&copy)?.modified()?, old);
    fx.photo("imports/DSCF0001.RAF");
    Ok(())
}

#[test]
fn a_copy_named_but_not_journalled_is_never_taken_for_no_change() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    // Named, and the journal can't say so.
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    fx.fail_journal_with(
        "BEFORE UPDATE OF state ON file_operation_members WHEN NEW.state='copied'
         BEGIN SELECT RAISE(FAIL, 'disk full'); END",
    );
    let _ = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    let (photos, _) = items(&fx);
    assert!(library.join("DSCF0001.RAF").exists());
    assert_eq!(photos[0].state, ItemState::NeedsRecovery, "{photos:?}");
    assert_eq!(import::reserved_paths(&fx.cat)?.len(), 1);
    Ok(())
}

#[test]
fn a_copy_named_before_a_crash_is_added_with_the_card_gone() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::Rename, 0, Fault::CrashAfter),
    );
    // The card pulled: the copy is proven by the bytes journalled.
    std::fs::rename(&dir, dir.with_extension("away"))?;
    fx.recover(&Faulty::default());
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::Done, "{photos:?}");
    fx.photo("imports/DSCF0001.RAF");
    Ok(())
}

#[test]
fn a_folder_put_in_the_destination_s_place_is_never_written_to() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::CreateFile, 0, Fault::CrashBefore),
    );
    std::fs::rename(&library, fx.root.join("aside"))?;
    std::fs::create_dir(&library)?;
    fx.recover(&Faulty::default());
    assert_eq!(std::fs::read_dir(&library)?.count(), 0);
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NoChange);
    Ok(())
}

#[test]
fn bursts_are_stacked_when_recovery_adds_the_first_photo() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    request.defaults = NewPhotoDefaults::default().with_options(crate::catalog::ImportOptions {
        stack_bursts: true,
        ..Default::default()
    });
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::Rename, 0, Fault::CrashAfter),
    );
    fx.recover(&Faulty::default());
    assert_eq!(fx.cat.pending_burst_stacks()?.len(), 1);
    Ok(())
}

#[test]
fn a_sidecar_there_is_never_taken_for_an_imported_photo_s() -> Result<()> {
    let fx = fixture(&["imports/A.xmp"]);
    let dir = card(&fx, &["A.NEF"]);
    let request = request(
        &fx.root.join("imports"),
        vec![source(&dir.join("A.NEF"), None)],
        into_one(),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(fx.root.join("imports/A-2.NEF").as_path())
    );
    Ok(())
}

#[test]
fn a_name_too_long_with_its_extension_is_refused_when_planned() -> Result<()> {
    let fx = fixture(&["imports/keep.dng"]);
    let dir = card(&fx, &["B.NEF"]);
    let mut request = request(
        &fx.root.join("imports"),
        vec![source(&dir.join("B.NEF"), None)],
        into_one(),
    );
    request.naming = Some(NameTemplate {
        naming: Naming::Filename,
        text: "x".repeat(253),
        start: 1,
        padding: 1,
        tokens: Some(TokenTemplate::parse("{{custom_token}}")),
    });
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(plan.photos[0].destination, None, "{plan:?}");
    assert!(!plan.can_run());
    Ok(())
}

/// Folders an earlier import made, empty in the catalog and gone from the
/// disk, are made again for the next one, as the folders they were.
#[test]
fn an_empty_catalog_folder_missing_on_disk_is_made_again() -> Result<()> {
    let mut fx = fixture(&["imports/keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    let of_day = |name: &str, day: &str| {
        request(
            &library,
            vec![source(
                &dir.join(name),
                Some(&format!("{day}T10:00:00.000")),
            )],
            Organize::ByDate(DateFolders::YearThenDate),
        )
    };
    let first = of_day("DSCF0001.RAF", "2024-05-01");
    let (imported, _) = ran(import_on(&mut fx, &first, &Faulty::default()));
    let folders = |fx: &Fx| -> Result<Vec<String>> {
        let db = fx.cat.db_for_tests();
        let mut rows = db.prepare("SELECT relative_path FROM folders ORDER BY 1")?;
        let rows = rows.query_map([], |r| r.get::<_, String>(0))?;
        // Windows stores them with its own separator.
        Ok(rows
            .map(|r| r.map(|path| path.replace('\\', "/")))
            .collect::<rusqlite::Result<_>>()?)
    };
    let before = folders(&fx)?;
    // The photo leaves the catalog, its folders the disk alone.
    let op = FileOp::RemoveFromCatalog { photos: imported };
    let plan = super::plan::plan(&fx.cat, op)?;
    let gone = super::execute(&mut fx.cat, plan.confirm(), &NoTrash, Cancel::NEVER)?;
    assert_eq!(gone.stopped, None);
    std::fs::remove_dir_all(library.join("2024"))?;
    assert_eq!(folders(&fx)?, before);
    for (name, day) in [
        ("DSCF0001.RAF", "2024-05-01"),
        ("DSCF0002.RAF", "2024-05-02"),
    ] {
        let request = of_day(name, day);
        let (imported, skipped) = ran(import_on(&mut fx, &request, &Faulty::default()));
        assert_eq!((imported.len(), skipped.len()), (1, 0), "{skipped:?}");
        let there = library.join(format!("2024/{day}/{name}"));
        assert_eq!(path_of(&fx, imported[0]), there);
        assert!(there.is_file());
    }
    let mut after = before;
    after.push("imports/2024/2024-05-02".into());
    assert_eq!(folders(&fx)?, after, "each folder once");
    Ok(())
}

/// As above for folders several deep, whose paths the catalog builds name by
/// name: on Windows they aren't the same text as a path joined at once.
#[test]
fn empty_folders_several_deep_are_made_again() -> Result<()> {
    let mut fx = fixture(&["imports/keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let root = fx.cat.roots()?[0].0;
    for folder in ["2024", "2024/2024-05", "2024/2024-05/2024-05-01"] {
        let path = format!("imports/{folder}");
        fx.cat.db_for_tests().execute(
            "INSERT INTO folders(root, relative_path) VALUES (?, ?)",
            rusqlite::params![root.0, path],
        )?;
    }
    let request = request(
        &fx.root.join("imports"),
        vec![source(
            &dir.join("DSCF0001.RAF"),
            Some("2024-05-01T10:00:00.000"),
        )],
        Organize::ByDate(DateFolders::YearMonthDate),
    );
    let (imported, skipped) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!((imported.len(), skipped.len()), (1, 0), "{skipped:?}");
    let made = "imports/2024/2024-05/2024-05-01/DSCF0001.RAF";
    assert!(fx.root.join(made).is_file());
    let twice: i64 = fx.cat.db_for_tests().query_row(
        "SELECT count(*) - count(DISTINCT relative_path) FROM folders",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(twice, 0);
    Ok(())
}

/// A folder the catalog has twice is refused before anything is copied.
#[test]
fn an_empty_folder_the_catalog_has_twice_is_refused() -> Result<()> {
    let fx = fixture(&["imports/keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let root = fx.cat.roots()?[0].0;
    for _ in 0..2 {
        fx.cat.db_for_tests().execute(
            "INSERT INTO folders(root, relative_path) VALUES (?, 'imports/2024-05-01')",
            [root.0],
        )?;
    }
    let request = request(
        &fx.root.join("imports"),
        vec![source(
            &dir.join("DSCF0001.RAF"),
            Some("2024-05-01T10:00:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    let why = plan.photos[0].skipped.as_deref().unwrap_or_default();
    assert!(why.contains("another folder named 2024-05-01"), "{plan:?}");
    assert!(!plan.can_run());
    Ok(())
}

#[test]
fn a_catalog_folder_missing_on_disk_is_never_made_over() -> Result<()> {
    let fx = fixture(&["imports/2024-05-01/keep.dng"]);
    std::fs::remove_dir_all(fx.root.join("imports/2024-05-01"))?;
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let request = request(
        &fx.root.join("imports"),
        vec![source(
            &dir.join("DSCF0001.RAF"),
            Some("2024-05-01T10:00:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert!(
        plan.photos[0]
            .skipped
            .as_deref()
            .is_some_and(|s| s.contains("missing")),
        "{plan:?}"
    );
    assert!(!plan.can_run());
    Ok(())
}

#[test]
fn a_sidecar_put_there_before_the_commit_is_never_read_as_the_photo_s() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.NEF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(&library, vec![source(&dir.join("A.NEF"), None)], into_one());
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    fx.fail_journal_with("BEFORE INSERT ON photos BEGIN SELECT RAISE(FAIL, 'disk full'); END");
    let _ = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    fx.reopen();
    std::fs::write(library.join("A.xmp"), b"someone else's")?;
    fx.recover(&Faulty::default());
    assert!(
        fx.cat
            .photos()?
            .iter()
            .all(|p| p.path != library.join("A.NEF"))
    );
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NeedsRecovery);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_read_only_copy_written_whole_before_a_crash_is_named_on_recovery() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let file = dir.join("DSCF0001.RAF");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444))?;
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(&library, vec![source(&file, None)], into_one());
    // Every step but its name done: its permissions too.
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::Rename, 0, Fault::CrashBefore),
    );
    fx.recover(&Faulty::default());
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::Done, "{photos:?}");
    fx.photo("imports/DSCF0001.RAF");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_partial_made_read_only_before_its_steps_finish_is_finished_on_recovery() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let file = dir.join("DSCF0001.RAF");
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    std::fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(old)?;
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(&library, vec![source(&file, None)], into_one());
    // Written whole, not synced nor dated, and read-only, as a umask of
    // 0222 makes it.
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::SyncFile, 0, Fault::CrashBefore),
    );
    let partial = std::fs::read_dir(&library)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().ends_with(".rawmakase-part"))
        .expect("the partial copy");
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o444))?;
    fx.recover(&Faulty::default());
    let copy = library.join("DSCF0001.RAF");
    assert_eq!(std::fs::metadata(&copy)?.modified()?, old);
    assert_eq!(
        std::fs::metadata(&copy)?.permissions().mode() & 0o777,
        std::fs::metadata(&file)?.permissions().mode() & 0o777
    );
    fx.photo("imports/DSCF0001.RAF");
    Ok(())
}

#[test]
fn a_folder_that_can_t_be_listed_at_the_commit_adds_nothing() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.NEF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let request = request(&library, vec![source(&dir.join("A.NEF"), None)], into_one());
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    fx.fail_journal_with("BEFORE INSERT ON photos BEGIN SELECT RAISE(FAIL, 'disk full'); END");
    let _ = import::execute_on(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    fx.reopen();
    let (photos, _) = items(&fx);
    let disk = Faulty::default();
    disk.unlistable.borrow_mut().push(library.clone());
    let folders = fx
        .cat
        .db
        .snapshot(|s| Ok(super::plan::Folders::index(&fx.cat.locate_folders(s)?)))?;
    assert!(
        fx.cat
            .db
            .snapshot(|s| import::foreign_companion(&disk, s, &folders, &photos[0], &library))
            .is_err()
    );
    Ok(())
}

#[test]
fn the_duplicate_flagged_is_the_one_an_import_of_both_leaves_out() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let base = fx.dir.path().canonicalize()?.join("card");
    for (d, f) in [("01", "SHOT.RAF"), ("02", "shot.RAF")] {
        std::fs::create_dir_all(base.join(d))?;
        std::fs::write(base.join(d).join(f), bytes("shot"))?;
    }
    let at = Some("2024-05-01T10:00:00.000");
    // As a scan lists them; planning takes SHOT.RAF first.
    let sources = vec![
        source(&base.join("02/shot.RAF"), at),
        source(&base.join("01/SHOT.RAF"), at),
    ];
    assert_eq!(
        suspected_duplicates(&fx.cat, &sources)?,
        [Some(Duplicate::InImport), None]
    );
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    // Without Don't Import Suspected Duplicates both are imported.
    let mut both = request(&library, sources, into_one());
    both.skip_duplicates = false;
    let (imported, skipped) = ran(import_on(&mut fx, &both, &Faulty::default()));
    assert_eq!((imported.len(), skipped.len()), (2, 0), "{skipped:?}");
    Ok(())
}

/// Lightroom Classic's Date Format menu, as it shows 19 November 2026,
/// in its order (measured 2026-11-19).
#[test]
fn date_formats_are_lightroom_s_menu() {
    let shown: Vec<Vec<String>> = DateFolders::GROUPS
        .iter()
        .map(|g| {
            g.iter()
                .map(|f| f.label("2026-11-19T10:00:00.000"))
                .collect()
        })
        .collect();
    assert_eq!(
        shown,
        [
            vec!["2026/11-19", "2026/2026-11-19", "2026/November 19"],
            vec!["2026/11", "2026/Nov", "2026/November"],
            vec!["2026/11/19", "2026/November/19", "2026/2026-11/2026-11-19"],
            vec!["2026-11-19", "2026 Nov 19", "2026 November 19", "20261119"],
        ]
    );
    // Kept by Lightroom's own template.
    assert_eq!(
        serde_json::to_string(&DateFolders::YearMonthDate).unwrap(),
        r#""%Y/%Y-%m/%Y-%m-%d""#
    );
    assert_eq!(
        DateFolders::Date
            .folders("2026-07-07T07:07:07.000")
            .unwrap(),
        ["2026-07-07"]
    );
    assert_eq!(DateFolders::Date.folders("no date"), None);
}

#[test]
fn into_subfolder_comes_before_the_folders_organize_makes() -> Result<()> {
    let fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let card_root = dir.parent().unwrap().parent().unwrap().to_path_buf();
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let at = Some("2026-07-07T07:07:07.000");
    let mut by_date = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), at)],
        Organize::ByDate(DateFolders::YearThenDate),
    );
    by_date.subfolder = " Shoot ".into();
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &by_date)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("Shoot/2026/2026-07-07/DSCF0001.RAF").as_path())
    );
    // By original folders: the folder chosen as the source, and below.
    let mut original = by_date;
    original.organize = Organize::ByOriginalFolders;
    original.source = card_root;
    original.subfolder.clear();
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &original)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("card/DCIM/100FUJI/DSCF0001.RAF").as_path())
    );
    // A photo without a date of any kind isn't filed under one.
    let undated = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        Organize::ByDate(DateFolders::Date),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &undated)?;
    assert_eq!(plan.photos[0].destination, None);
    assert!(!plan.can_run());
    Ok(())
}

#[test]
fn a_renamed_photo_s_extension_follows_extensions_and_shoot_name_names_it() -> Result<()> {
    let fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0001.xmp"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    // Kept names keep their extension, whatever Extensions says.
    request.extensions = ExtensionCase::Lowercase;
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("DSCF0001.RAF").as_path())
    );
    request.naming = Some(NameTemplate {
        naming: Naming::Filename,
        text: String::new(),
        start: 1,
        padding: 1,
        tokens: Some(TokenTemplate::parse(
            crate::export_settings::IMPORT_BUILTIN[0].tokens,
        )),
    });
    request.shoot_name = "Wedding".into();
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("Wedding-0001.raf").as_path())
    );
    assert_eq!(
        plan.photos[0].companions,
        [library.join("Wedding-0001.xmp")]
    );
    Ok(())
}

/// A sidecar with a creator, a copyright and a keyword of its own.
const SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:creator><rdf:Seq><rdf:li>Sidecar Creator</rdf:li></rdf:Seq></dc:creator>
<dc:rights><rdf:Alt><rdf:li xml:lang="x-default">Sidecar Rights</rdf:li></rdf:Alt></dc:rights>
<dc:subject><rdf:Bag><rdf:li>sidecarkw</rdf:li></rdf:Bag></dc:subject>
</rdf:Description></rdf:RDF></x:xmpmeta>"#;

fn applied(fx: &Fx, id: PhotoId) -> (Vec<String>, Option<String>, Vec<String>) {
    let d = fx.cat.descriptive(id).unwrap();
    let creator = match d.creator {
        Some(crate::metadata::Value::Set(names)) => names,
        _ => Vec::new(),
    };
    let copyright = match d.copyright {
        Some(crate::metadata::Value::Set(langs)) => langs.default_text().map(Into::into),
        _ => None,
    };
    let mut keywords: Vec<String> = fx
        .cat
        .keywords(id)
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    keywords.sort();
    (creator, copyright, keywords)
}

fn apply_during_import() -> ImportMetadata {
    ImportMetadata {
        creator: "Preset Creator".into(),
        copyright: "Preset Copyright".into(),
        keywords: vec![vec!["importkw".into()]],
    }
}

/// Lightroom Classic's Apply During Import (measured 2026-11-19): Creator
/// and Copyright replace the sidecar's, keywords are added to its own.
#[test]
fn apply_during_import_replaces_creator_and_copyright_and_adds_keywords() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    std::fs::write(dir.join("DSCF0001.xmp"), SIDECAR)?;
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![
            source(&dir.join("DSCF0001.RAF"), None),
            source(&dir.join("DSCF0002.RAF"), None),
        ],
        into_one(),
    );
    // Without it, the sidecar's own.
    let (plain, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(
        applied(&fx, plain[0]),
        (
            vec!["Sidecar Creator".into()],
            Some("Sidecar Rights".into()),
            vec!["sidecarkw".into()]
        )
    );
    request.destination = fx.root.join("again");
    std::fs::create_dir(&request.destination)?;
    request.apply = apply_during_import();
    request.skip_duplicates = false;
    let (imported, _) = ran(import_on(&mut fx, &request, &Faulty::default()));
    assert_eq!(
        applied(&fx, imported[0]),
        (
            vec!["Preset Creator".into()],
            Some("Preset Copyright".into()),
            vec!["importkw".into(), "sidecarkw".into()]
        )
    );
    assert_eq!(
        applied(&fx, imported[1]),
        (
            vec!["Preset Creator".into()],
            Some("Preset Copyright".into()),
            vec!["importkw".into()]
        )
    );
    // The copies are the card's, byte for byte: nothing is written in them.
    assert_eq!(
        std::fs::read_to_string(request.destination.join("DSCF0001.xmp"))?,
        SIDECAR
    );
    Ok(())
}

#[test]
fn recovery_applies_what_the_run_was_asked_to() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    request.apply = apply_during_import();
    // Published, the process gone before its commit.
    crash_on(
        &mut fx,
        &request,
        &Faulty::at(Op::Rename, 0, Fault::CrashAfter),
    );
    let recovery = fx.recover(&Faulty::default());
    assert!(recovery.unfinished.is_empty(), "{recovery:?}");
    let id = fx.photo("imports/DSCF0001.RAF");
    assert_eq!(
        applied(&fx, id),
        (
            vec!["Preset Creator".into()],
            Some("Preset Copyright".into()),
            vec!["importkw".into()]
        )
    );
    Ok(())
}

/// A keyword the commit couldn't give is refused when planned: a commit
/// failing on every try would leave its item planned, and recovery, which
/// every file operation runs first, would fail with it.
#[test]
fn keywords_that_can_t_be_given_are_refused_before_anything_is_journalled() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut bad = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        into_one(),
    );
    for keywords in [vec![vec![]], vec![vec!["Places".into(), "  ".into()]]] {
        bad.apply.keywords = keywords;
        let plan = import::plan_with(&fx.cat, &Faulty::default(), &bad)?;
        assert!(plan.refused.is_some() && !plan.can_run(), "{plan:?}");
        let outcome = import_on(&mut fx, &bad, &Faulty::default());
        assert!(matches!(outcome, ImportOutcome::Changed(_)), "{outcome:?}");
    }
    let (photos, _) = items(&fx);
    assert!(photos.is_empty(), "nothing journalled");
    // The next import, and recovery, go on.
    let good = request(
        &library,
        vec![source(&dir.join("DSCF0002.RAF"), None)],
        into_one(),
    );
    let (imported, _) = ran(import_on(&mut fx, &good, &Faulty::default()));
    assert_eq!(imported.len(), 1);
    assert!(fx.recover(&Faulty::default()).unfinished.is_empty());
    Ok(())
}

#[test]
fn by_original_folders_from_a_drive_s_root_says_why_nothing_goes() -> Result<()> {
    let fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut request = request(
        &library,
        vec![source(&dir.join("DSCF0001.RAF"), None)],
        Organize::ByOriginalFolders,
    );
    request.source = PathBuf::from("/");
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &request)?;
    assert_eq!(
        plan.photos[0].skipped.as_deref(),
        Some("By original folders needs a folder as the source, not a whole drive.")
    );
    Ok(())
}

#[test]
fn apply_during_import_enqueues_matching_sidecar_fields() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    fx.cat
        .set_sidecar_settings(crate::catalog::SidecarSettings {
            auto_write: true,
            write_develop: false,
            naming: crate::catalog::SidecarNaming::FullExtension,
        })?;
    let dir = card(&fx, &["CARD_001.ARW"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut req = request(
        &library,
        vec![source(&dir.join("CARD_001.ARW"), None)],
        into_one(),
    );
    req.apply = ImportMetadata {
        creator: "Jane Doe".into(),
        copyright: "© 2026 Jane".into(),
        keywords: vec![vec!["Trip".into()]],
    };
    let (imported, _) = ran(import_on(&mut fx, &req, &Faulty::default()));
    assert_eq!(imported.len(), 1);
    let snap = fx
        .cat
        .sidecar_snapshot(imported[0], "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    let (_, fields) = snap.pending.expect("Apply During Import must enqueue");
    assert_eq!(
        fields,
        crate::xmp::sidecar::SidecarFields::CREATOR
            | crate::xmp::sidecar::SidecarFields::COPYRIGHT
            | crate::xmp::sidecar::SidecarFields::KEYWORDS
    );
    Ok(())
}

/// Each photo is told of once it is in the catalog, where another
/// connection sees it and can change it while the rest is copied; and the
/// run's photos share one import batch, whatever folders it makes on the way.
#[test]
fn each_photo_can_be_used_as_soon_as_it_is_told_of() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let names = ["DSCF0001.RAF", "DSCF0002.RAF", "DSCF0003.RAF"];
    let dir = card(&fx, &names);
    let library = fx.root.join("imports");
    std::fs::create_dir_all(&library)?;
    // A day each: each makes its folder just before it is copied.
    let sources = (names.iter().zip(["01", "02", "03"]))
        .map(|(n, day)| source(&dir.join(n), Some(&format!("2024-05-{day}T10:00:00.000"))))
        .collect();
    let mut request = request(
        &library,
        sources,
        Organize::ByDate(DateFolders::YearThenDate),
    );
    // One that can't be copied is decided too, and adds nothing.
    request.sources[1].file.identity.prefix_hash = "changed".into();
    let disk = Faulty::default();
    let plan = import::plan_with(&fx.cat, &disk, &request)?;
    let mut other = Catalog::open(fx.cat.location())?;
    let mut steps = Vec::new();
    let outcome = import::execute_telling(
        &mut fx.cat,
        &request,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &disk,
        &mut |step| {
            if let ImportStep::Decided { added, .. } = &step {
                for photo in other.photos_of(added).unwrap() {
                    assert!(photo.path.is_file());
                    other
                        .set_metadata_of(&[(photo.id, 4, 1, String::new())])
                        .unwrap();
                }
            }
            if !matches!(step, ImportStep::Reading(_)) {
                steps.push(step);
            }
        },
    )?;
    let (imported, skipped) = ran(outcome);
    assert_eq!((imported.len(), skipped.len()), (2, 1));
    let decided = |added: &[PhotoId]| ImportStep::Decided {
        added: added.to_vec(),
        photos: 1,
    };
    assert_eq!(
        steps,
        [
            ImportStep::Began,
            decided(&imported[..1]),
            decided(&[]),
            decided(&imported[1..]),
        ]
    );
    for photo in fx.cat.photos_of(&imported)? {
        assert_eq!((photo.rating, photo.flag), (4, 1), "the import kept it");
    }
    let mut previous = fx.cat.previous_import()?;
    previous.sort();
    assert_eq!(previous, imported);
    // Asked for twice, each is given once, whole.
    let twice: Vec<PhotoId> = imported.iter().chain(&imported).copied().collect();
    assert_eq!(fx.cat.photos_of(&twice)?.len(), imported.len());
    Ok(())
}

/// What a crash left is decided first, and told of before the run begins: it
/// may have moved or removed photos the caller still lists.
#[test]
fn what_a_crash_left_is_told_of_before_the_run_begins() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0002.RAF"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let one = |name: &str| request(&library, vec![source(&dir.join(name), None)], into_one());
    let first = one("DSCF0001.RAF");
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &first)?;
    let disk = Faulty::at(Op::Rename, 0, Fault::CrashAfter);
    assert!(crashes(|| {
        let _ = import::execute_on(&mut fx.cat, &first, &plan, &NoTrash, Cancel::NEVER, &disk);
    }));
    fx.reopen();
    let second = one("DSCF0002.RAF");
    for (nth, expected) in [(0, vec!["recovered", "began"]), (1, vec!["began"])] {
        // Nothing is left for the second run, which imports the photo again.
        let mut second = second.clone();
        second.skip_duplicates = nth == 0;
        let disk = Faulty::default();
        let plan = import::plan_with(&fx.cat, &disk, &second)?;
        let mut steps = Vec::new();
        let outcome = import::execute_telling(
            &mut fx.cat,
            &second,
            &plan,
            &NoTrash,
            Cancel::NEVER,
            &disk,
            &mut |step| steps.push(step),
        )?;
        // A plan can change with what was decided; it is told of all the same.
        let begins: Vec<_> = (steps.into_iter())
            .filter_map(|s| match s {
                ImportStep::Recovered(recovery) => {
                    assert_eq!(recovery.finished.len(), 2, "the photo and the run's end");
                    Some("recovered")
                }
                ImportStep::Began => Some("began"),
                ImportStep::Decided { .. } | ImportStep::Reading(_) => None,
            })
            .collect();
        match outcome {
            ImportOutcome::Changed(_) => assert_eq!(begins, expected[..1]),
            _ => assert_eq!(begins, expected),
        }
    }
    let recovered = fx.photo("imports/DSCF0001.RAF");
    assert!(fx.cat.photos()?.iter().any(|p| p.id == recovered));
    Ok(())
}

/// Another spelling of `dir` than `std::fs::canonicalize` returns: a symbolic
/// link on Unix, and the unprefixed drive path (without `\\?\`) on Windows, as
/// Lightroom catalog imports and Locate Folder store roots (#1682).
fn alternate_spelling(fx: &Fx, dir: &Path, name: &str) -> Result<PathBuf> {
    #[cfg(unix)]
    let spelled = {
        let link = fx.dir.path().join(name);
        std::os::unix::fs::symlink(dir, &link)?;
        link
    };
    #[cfg(windows)]
    let spelled = {
        let _ = (fx, name);
        PathBuf::from(
            dir.to_string_lossy()
                .strip_prefix(r"\\?\")
                .expect("a canonical path")
                .to_string(),
        )
    };
    assert_ne!(spelled, dir);
    Ok(spelled)
}

/// Issue #1682: importing into a root whose stored location differs in
/// spelling from its canonical path (on Windows without `\\?\`, or through a
/// symbolic link on Unix) succeeds for both new date subfolders and existing
/// folders, whether the spelling lives on `roots.original_path` or in
/// `folder_locations`.
#[test]
fn a_root_stored_under_another_spelling_imports_by_date_and_into_existing_folder() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW", "DSC00561.JPG", "DSC00562.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "photo-download-link")?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;

    // 1. New date subfolder under the alternate-spelling root.
    let by_date = request(
        &spelled,
        vec![
            source(&dir.join("DSC00561.ARW"), Some("2026-12-19T17:30:00.000")),
            source(&dir.join("DSC00561.JPG"), Some("2026-12-19T17:30:00.000")),
        ],
        Organize::ByDate(DateFolders::Date),
    );
    let (imported, skipped) = ran(import_on(&mut fx, &by_date, &Faulty::default()));
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(imported.len(), 2);
    assert_eq!(
        path_of(&fx, imported[0]),
        spelled.join("2026-12-19/DSC00561.ARW")
    );
    assert_eq!(
        path_of(&fx, imported[1]),
        spelled.join("2026-12-19/DSC00561.JPG")
    );
    assert!(fx.root.join("2026-12-19/DSC00561.ARW").is_file());

    // 2. Existing subfolder under a `folder_locations` override with another
    // spelling (as Locate Root Folder stores on Windows).
    let relinked = alternate_spelling(&fx, &fx.root, "relinked-download-link")?;
    let root_id = fx.cat.roots()?[0].0;
    fx.cat.relink_root(root_id, &relinked)?;
    let into_existing = request(
        &relinked.join("2026-12-19"),
        vec![source(
            &dir.join("DSC00562.ARW"),
            Some("2026-12-19T17:31:00.000"),
        )],
        into_one(),
    );
    let (imported2, skipped2) = ran(import_on(&mut fx, &into_existing, &Faulty::default()));
    assert!(skipped2.is_empty(), "{skipped2:?}");
    assert_eq!(imported2.len(), 1);
    assert_eq!(
        path_of(&fx, imported2[0]),
        relinked.join("2026-12-19/DSC00562.ARW")
    );
    Ok(())
}

/// Crash recovery carries on and commits an import into a root stored under
/// another spelling instead of rejecting it as relocated (#1682).
#[test]
fn crash_recovery_completes_import_into_root_with_another_spelling() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "recover-link")?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;
    let req = request(
        &spelled,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));
    let recovered = fx.recover(&Faulty::default());
    assert!(recovered.unfinished.is_empty(), "{recovered:?}");
    let (photos, finish) = items(&fx);
    assert_eq!(photos[0].state, ItemState::Done);
    assert_eq!(finish[0].state, ItemState::Done);
    assert!(
        fx.cat
            .photos()?
            .iter()
            .any(|p| p.path == spelled.join("2026-12-19/DSC00561.ARW"))
    );
    Ok(())
}

/// Actually relocating the destination root (or an existing intermediate folder)
/// after an import is journalled still stops remaining items with `RELOCATED`,
/// and retargeting a symlinked root before recovery stops recovery too.
#[test]
fn relocating_destination_mid_import_still_stops_remaining_items() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["A.ARW", "B.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "mid-import-link")?;
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere");
    std::fs::create_dir(&elsewhere)?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;
    let root_id = fx.cat.roots()?[0].0;
    let req = request(
        &spelled,
        vec![
            source(&dir.join("A.ARW"), Some("2026-12-19T10:00:00.000")),
            source(&dir.join("B.ARW"), Some("2026-12-20T10:00:00.000")),
        ],
        Organize::ByDate(DateFolders::Date),
    );
    let disk = Faulty::default();
    let plan = import::plan_with(&fx.cat, &disk, &req)?;
    let mut other = Catalog::open(fx.cat.location())?;
    let mut relocated = false;
    let outcome = import::execute_telling(
        &mut fx.cat,
        &req,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &disk,
        &mut |step| {
            if matches!(step, ImportStep::Decided { .. }) && !relocated {
                relocated = true;
                other.relink_root(root_id, &elsewhere).unwrap();
            }
        },
    )?;
    let (imported, skipped) = ran(outcome);
    assert_eq!(imported.len(), 1);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].1, super::preconditions::RELOCATED);
    assert!(!fx.root.join("2026-12-20").exists());
    Ok(())
}

/// On Unix, if a root stored through a symbolic link is retargeted to another
/// directory on disk after a crash and before recovery, recovery rejects the
/// item as relocated rather than committing into the old target directory.
#[cfg(unix)]
#[test]
fn retargeting_symlinked_root_before_recovery_rejects_as_relocated() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "retarget-link")?;
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("2026-12-19"))?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;
    let req = request(
        &spelled,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));
    std::fs::remove_file(&spelled)?;
    std::os::unix::fs::symlink(&elsewhere, &spelled)?;
    fx.recover(&Faulty::default());
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::NeedsRecovery);
    assert_eq!(
        photos[0].error.as_deref(),
        Some(super::preconditions::RELOCATED)
    );
    assert!(
        fx.cat
            .photos()?
            .iter()
            .all(|p| p.path.file_name() != Some(std::ffi::OsStr::new("DSC00561.ARW")))
    );
    Ok(())
}

/// Relocating an existing intermediate folder after journalling stops
/// `make_folders` from creating a new child folder under the old disk path.
#[test]
fn relocating_existing_intermediate_folder_mid_import_stops_creating_child() -> Result<()> {
    let mut fx = fixture(&["2026/keep.dng"]);
    let dir = card(&fx, &["A.ARW", "B.ARW"]);
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere-2026");
    std::fs::create_dir(&elsewhere)?;
    let req = request(
        &fx.root,
        vec![
            source(&dir.join("A.ARW"), Some("2026-12-19T10:00:00.000")),
            source(&dir.join("B.ARW"), Some("2026-12-20T10:00:00.000")),
        ],
        Organize::ByDate(DateFolders::YearThenDate),
    );
    let disk = Faulty::default();
    let plan = import::plan_with(&fx.cat, &disk, &req)?;
    let root_id = fx.cat.roots()?[0].0;
    let mut other = Catalog::open(fx.cat.location())?;
    let mut relocated = false;
    let outcome = import::execute_telling(
        &mut fx.cat,
        &req,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &disk,
        &mut |step| {
            if matches!(step, ImportStep::Decided { .. }) && !relocated {
                relocated = true;
                other
                    .relink_folder_at(root_id, "2026", &elsewhere, crate::catalog::Overrides::Keep)
                    .unwrap();
            }
        },
    )?;
    let (imported, skipped) = ran(outcome);
    assert_eq!(imported.len(), 1);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].1, super::preconditions::RELOCATED);
    assert!(!fx.root.join("2026/2026-12-20").exists());
    Ok(())
}

/// Synchronize Folder leaves out files of an unresolved import even when the
/// root is stored under an alternate spelling, so recovery can commit them
/// with their import facts and metadata intact.
#[test]
fn synchronize_folder_leaves_out_unresolved_import_on_alternate_spelling_root() -> Result<()> {
    use crate::catalog::folder_sync::{SyncScope, scan};

    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "sync-reserved-link")?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;
    let req = request(
        &spelled,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));
    let inputs = fx.cat.sync_inputs(SyncScope::All)?;
    let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
    let applied = fx.cat.apply_folder_sync(
        &plan,
        &plan.default_accepted(),
        &|_| true,
        None,
        &Default::default(),
    )?;
    assert_eq!(applied.added, 0, "{applied:?}");
    assert!(
        applied.skipped.iter().any(|n| n.reason == "being imported"),
        "{applied:?}"
    );
    let recovered = fx.recover(&Faulty::default());
    assert!(recovered.unfinished.is_empty(), "{recovered:?}");
    let (photos, _) = items(&fx);
    assert_eq!(photos[0].state, ItemState::Done);
    Ok(())
}

/// Planning refuses a new subfolder when another root has a missing catalog
/// folder resolving to that alternate-spelling path.
#[test]
fn plan_refuses_missing_folder_of_another_root_under_alternate_spelling() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "overlap-root-link")?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [spelled.to_string_lossy()],
    )?;
    let missing_other = spelled.join("2026-12-19");
    fx.add_row(&missing_other, "", "OLD.ARW");
    let req = request(
        &spelled,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    let plan = import::plan_with(&fx.cat, &Faulty::default(), &req)?;
    assert!(!plan.can_run(), "{plan:?}");
    assert!(
        plan.photos[0]
            .skipped
            .as_deref()
            .is_some_and(|s| s.contains("missing")),
        "{plan:?}"
    );
    Ok(())
}

/// If an existing intermediate folder is moved aside and replaced with a
/// symbolic link mid-import, `make_folders` refuses it rather than copying
/// through the symlink.
#[cfg(unix)]
#[test]
fn intermediate_folder_replaced_by_symlink_mid_import_is_rejected() -> Result<()> {
    let mut fx = fixture(&["2026/2026-12-19/keep.dng", "2026/2026-12-20/keep2.dng"]);
    let dir = card(&fx, &["A.ARW", "B.ARW"]);
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere-2026");
    let req = request(
        &fx.root,
        vec![
            source(&dir.join("A.ARW"), Some("2026-12-19T10:00:00.000")),
            source(&dir.join("B.ARW"), Some("2026-12-20T10:00:00.000")),
        ],
        Organize::ByDate(DateFolders::YearThenDate),
    );
    let disk = Faulty::default();
    let plan = import::plan_with(&fx.cat, &disk, &req)?;
    let mut swapped = false;
    let outcome = import::execute_telling(
        &mut fx.cat,
        &req,
        &plan,
        &NoTrash,
        Cancel::NEVER,
        &disk,
        &mut |step| {
            if matches!(step, ImportStep::Decided { .. }) && !swapped {
                swapped = true;
                std::fs::rename(fx.root.join("2026"), &elsewhere).unwrap();
                std::os::unix::fs::symlink(&elsewhere, fx.root.join("2026")).unwrap();
            }
        },
    )?;
    let (imported, skipped) = ran(outcome);
    assert_eq!(imported.len(), 1);
    assert_eq!(skipped.len(), 1);
    assert!(!elsewhere.join("2026-12-20/B.ARW").exists());
    Ok(())
}

/// Lightroom catalogs store roots with forward slashes and a trailing slash
/// (e.g. `F:/PhotoDownload/` on Windows); importing by date still succeeds.
#[test]
fn lightroom_trailing_slash_root_imports_by_date() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let spelled = alternate_spelling(&fx, &fx.root, "lr-root-link")?;
    let mut lr_path = spelled.to_string_lossy().replace('\\', "/");
    if !lr_path.ends_with('/') {
        lr_path.push('/');
    }
    fx.cat
        .db_for_tests()
        .execute("UPDATE roots SET original_path=?", [&lr_path])?;
    let req = request(
        &spelled,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    let (imported, skipped) = ran(import_on(&mut fx, &req, &Faulty::default()));
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(imported.len(), 1);
    assert!(fx.root.join("2026-12-19/DSC00561.ARW").is_file());
    Ok(())
}

/// Recovery finishes a pre-change journalled `Role::Photos` item whose JSON
/// omits the `resolved` field.
#[test]
fn recovery_handles_legacy_journal_row_without_resolved_field() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let req = request(
        &library,
        vec![source(&dir.join("DSC00561.ARW"), None)],
        into_one(),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));
    // Verify the serialized JSON omits `"resolved"` when it equals `dir`.
    let json: String = fx.cat.db_for_tests().query_row(
        "SELECT preconditions FROM file_operations WHERE kind='import_copy' AND preconditions LIKE '%\"photos\"%'",
        [],
        |r| r.get(0),
    )?;
    assert!(!json.contains("\"resolved\""), "{json}");
    let recovered = fx.recover(&Faulty::default());
    assert!(recovered.unfinished.is_empty(), "{recovered:?}");
    fx.photo("imports/DSC00561.ARW");
    Ok(())
}

/// An existing intermediate folder with an alternate-spelling override in
/// `folder_locations` still lets a new child date folder be created and
/// imported into.
#[test]
fn existing_intermediate_folder_with_alternate_spelling_override_imports_child() -> Result<()> {
    let mut fx = fixture(&["2026/keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let override_spelled = alternate_spelling(&fx, &fx.root.join("2026"), "override-2026-link")?;
    let root_id = fx.cat.roots()?[0].0;
    fx.cat.relink_folder_at(
        root_id,
        "2026",
        &override_spelled,
        crate::catalog::Overrides::Keep,
    )?;
    let req = request(
        &fx.root,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::YearThenDate),
    );
    let (imported, skipped) = ran(import_on(&mut fx, &req, &Faulty::default()));
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        path_of(&fx, imported[0]),
        override_spelled.join("2026-12-19/DSC00561.ARW")
    );
    Ok(())
}

/// A root whose stored path differs from canonical only by a trailing slash
/// (as Lightroom writes Unix/macOS roots) still journals `resolved` so
/// `import::reserved` and `folder::arrive` see the exact stored spelling.
#[test]
fn trailing_slash_only_root_keeps_resolved_spelling_in_journal() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let mut with_slash = fx.root.to_string_lossy().into_owned();
    if !with_slash.ends_with(std::path::MAIN_SEPARATOR) {
        with_slash.push(std::path::MAIN_SEPARATOR);
    }
    fx.cat
        .db_for_tests()
        .execute("UPDATE roots SET original_path=?", [&with_slash])?;
    let req = request(
        &fx.root,
        vec![source(&dir.join("DSC00561.ARW"), None)],
        into_one(),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));
    let (photos, _) = items(&fx);
    let Subject::Import(ImportState {
        role: Role::Photos { resolved, .. },
        ..
    }) = &photos[0].subject
    else {
        panic!("expected photo import item");
    };
    assert_eq!(
        resolved.as_deref().map(Path::as_os_str),
        Some(std::ffi::OsStr::new(&with_slash))
    );
    let recovered = fx.recover(&Faulty::default());
    assert!(recovered.unfinished.is_empty(), "{recovered:?}");
    Ok(())
}

/// `folder::in_catalog` carries each matched folder's `RootId`, so `folder::add`
/// never mistakes another root's folder of the same logical name for its own.
#[test]
fn in_catalog_distinguishes_roots_with_same_logical_name() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let root1 = fx.cat.roots()?[0].0;
    let spelled = alternate_spelling(&fx, &fx.root, "second-root-link")?;
    fx.add_row(&spelled, "2026-12-19", "OTHER.ARW");
    let found = super::folder::in_catalog(
        &fx.cat.db,
        &fx.cat.opener.computer.id,
        root1,
        "2026-12-19",
        &[&fx.root.join("2026-12-19"), &spelled.join("2026-12-19")],
    )?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_ne!(found[0].1, root1);
    assert_eq!(found[0].2, "2026-12-19");
    Ok(())
}

/// Synchronize Folder checks reservations by canonical disk path: another
/// symlink alias pointing to the same directory stays reserved, while a
/// retargeted symlink pointing to a different directory does not falsely
/// reserve an unrelated file of the same name.
#[cfg(unix)]
#[test]
fn synchronize_folder_tracks_import_reservation_across_symlink_aliases_and_retargeting()
-> Result<()> {
    use crate::catalog::folder_sync::{SyncScope, scan};

    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSC00561.ARW"]);
    let link_a = alternate_spelling(&fx, &fx.root, "alias-a")?;
    let link_b = alternate_spelling(&fx, &fx.root, "alias-b")?;
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere-target");
    std::fs::create_dir_all(elsewhere.join("2026-12-19"))?;
    std::fs::write(elsewhere.join("2026-12-19/DSC00561.ARW"), bytes("other"))?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?",
        [link_a.to_string_lossy()],
    )?;
    let req = request(
        &link_a,
        vec![source(
            &dir.join("DSC00561.ARW"),
            Some("2026-12-19T17:30:00.000"),
        )],
        Organize::ByDate(DateFolders::Date),
    );
    crash_on(&mut fx, &req, &Faulty::at(Op::Rename, 0, Fault::CrashAfter));

    // 1. Another alias (link_b -> fx.root) still sees the pending copy as reserved.
    let root_id = fx.cat.roots()?[0].0;
    fx.cat.relink_root(root_id, &link_b)?;
    let inputs = fx.cat.sync_inputs(SyncScope::All)?;
    let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
    let applied = fx.cat.apply_folder_sync(
        &plan,
        &plan.default_accepted(),
        &|_| true,
        None,
        &Default::default(),
    )?;
    assert_eq!(applied.added, 0, "{applied:?}");
    assert!(
        applied.skipped.iter().any(|n| n.reason == "being imported"),
        "{applied:?}"
    );

    // 2. Retargeting link_a to a different directory does not reserve an
    // unrelated file of the same name there.
    fx.cat.clear_folder_location(root_id, "")?;
    std::fs::remove_file(&link_a)?;
    std::os::unix::fs::symlink(&elsewhere, &link_a)?;
    let inputs = fx.cat.sync_inputs(SyncScope::All)?;
    let plan = scan(&inputs, &|_| true, Cancel::NEVER, &|_| {})?;
    let applied = fx.cat.apply_folder_sync(
        &plan,
        &plan.default_accepted(),
        &|_| true,
        None,
        &Default::default(),
    )?;
    assert_eq!(applied.added, 1, "{applied:?}");
    assert!(
        applied.skipped.iter().all(|n| n.reason != "being imported"),
        "{applied:?}"
    );
    Ok(())
}

/// `folder::create` refuses to create a directory if a symlinked `parent_path`
/// no longer resolves to the canonical disk parent.
#[cfg(unix)]
#[test]
fn folder_create_rejects_retargeted_symlink_parent() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let link = alternate_spelling(&fx, &fx.root, "create-parent-link")?;
    let elsewhere = fx.dir.path().canonicalize()?.join("elsewhere-parent");
    std::fs::create_dir(&elsewhere)?;
    fx.cat
        .db_for_tests()
        .execute("UPDATE roots SET original_path=?", [link.to_string_lossy()])?;
    let root = fx.cat.roots()?[0].0;
    // Retarget the symlink after planning, before `folder::create`.
    std::fs::remove_file(&link)?;
    std::os::unix::fs::symlink(&elsewhere, &link)?;
    let new = super::folder::NewFolder {
        state: super::folder::FolderState {
            root,
            parent: String::new(),
            parent_path: link,
            name: "2026-12-19".into(),
            folder: None,
        },
        path: fx.root.join("2026-12-19"),
        rules: super::conflicts::Names(crate::fsops::probe(&fx.root, &[])),
    };
    let computer = fx.cat.opener.computer.id.clone();
    let made = super::folder::create(
        &mut fx.cat,
        ("test-batch", &computer),
        &Faulty::default(),
        &new,
        Cancel::NEVER,
    )?;
    assert!(made.is_none());
    assert!(!fx.root.join("2026-12-19").exists());
    Ok(())
}

/// A drive that can't say what it is (it was just taken away, or is coming
/// back) refuses the import as a missing folder does, so the dialog looks at it
/// again: an error would be the catalog's.
#[test]
fn a_destination_whose_drive_says_nothing_is_refused_until_it_does() -> Result<()> {
    let fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let photo = source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000"));
    let request = request(&fx.root, vec![photo], Organize::IntoOneFolder);
    let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let disk = Faulty {
        elsewhere: Some(fx.root.clone()),
        facts_fail: Some(fail.clone()),
        ..Faulty::default()
    };
    let plan = import::plan_with(&fx.cat, &disk, &request).expect("a plan");
    assert!(!plan.can_run());
    let why = plan.refused.as_deref().unwrap_or_default();
    assert!(why.contains("no facts"), "{why}");
    fail.store(false, std::sync::atomic::Ordering::Relaxed);
    let plan = import::plan_with(&fx.cat, &disk, &request).expect("a plan");
    assert!(plan.can_run(), "{plan:?}");
    Ok(())
}

/// An empty folder missing on disk is made again in a root stored under another
/// spelling of its path too, as the catalog's own folder.
#[test]
fn an_empty_folder_of_a_root_spelled_otherwise_is_made_again() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF"]);
    let spelled = alternate_spelling(&fx, &fx.root, "library-link")?;
    fx.cat.db_for_tests().execute(
        "UPDATE roots SET original_path=?1",
        [spelled.to_string_lossy().into_owned()],
    )?;
    let of_day = || {
        let photo = source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000"));
        let by_date = Organize::ByDate(DateFolders::YearThenDate);
        request(&spelled, vec![photo], by_date)
    };
    let first = of_day();
    let (imported, skipped) = ran(import_on(&mut fx, &first, &Faulty::default()));
    assert_eq!((imported.len(), skipped.len()), (1, 0), "{skipped:?}");
    let count = |fx: &Fx| -> Result<i64> {
        let db = fx.cat.db_for_tests();
        Ok(db.query_row("SELECT count(*) FROM folders", [], |r| r.get(0))?)
    };
    let before = count(&fx)?;
    let op = FileOp::RemoveFromCatalog { photos: imported };
    let plan = super::plan::plan(&fx.cat, op)?;
    let gone = super::execute(&mut fx.cat, plan.confirm(), &NoTrash, Cancel::NEVER)?;
    assert_eq!(gone.stopped, None);
    std::fs::remove_dir_all(fx.root.join("2024"))?;
    let again = of_day();
    let (imported, skipped) = ran(import_on(&mut fx, &again, &Faulty::default()));
    assert_eq!((imported.len(), skipped.len()), (1, 0), "{skipped:?}");
    assert!(fx.root.join("2024/2024-05-01/DSCF0001.RAF").is_file());
    assert_eq!(count(&fx)?, before, "each folder once");
    Ok(())
}

#[test]
fn import_copy_carries_paired_jpeg_applies_extension_case_and_recovers() -> Result<()> {
    let mut fx = fixture(&["keep.dng"]);
    let dir = card(&fx, &["DSCF0001.RAF", "DSCF0001.JPG"]);
    let mut photo = source(&dir.join("DSCF0001.RAF"), Some("2024-05-01T10:00:00.000"));
    photo
        .sidecars
        .push(import::scan_file(&dir.join("DSCF0001.JPG"))?);
    assert!(photo.has_jpeg_sidecar());
    assert_eq!(
        photo.bytes(),
        photo.file.identity.size + photo.sidecars[0].identity.size
    );

    let library = fx.root.join("imports");
    std::fs::create_dir(&library)?;
    let mut req = request(&library, vec![photo], into_one());
    req.naming = Some(NameTemplate::default());
    req.extensions = ExtensionCase::Lowercase;
    let (imported, skipped) = ran(import_on(&mut fx, &req, &Faulty::default()));
    assert_eq!((imported.len(), skipped.len()), (1, 0), "{skipped:?}");
    assert!(library.join("DSCF0001.raf").is_file());
    assert!(library.join("DSCF0001.jpg").is_file());
    let inserted = &fx.cat.photos_of(&imported)?[0];
    assert_eq!(inserted.filename, "DSCF0001.raf");
    assert_eq!(inserted.sidecars, ["jpg"]);

    // Crash recovery after copy completes but before catalog commit finishes
    // still records photo_sidecars via `sidecar_members`.
    let dir2 = card(&fx, &["DSCF0002.RAF", "DSCF0002.JPG"]);
    let mut photo2 = source(&dir2.join("DSCF0002.RAF"), Some("2024-05-01T10:05:00.000"));
    photo2
        .sidecars
        .push(import::scan_file(&dir2.join("DSCF0002.JPG"))?);
    let req2 = request(&library, vec![photo2], into_one());
    let plan2 = import::plan_with(&fx.cat, &Faulty::default(), &req2)?;
    fx.fail_journal_with("BEFORE INSERT ON photos BEGIN SELECT RAISE(FAIL, 'crash'); END");
    let _ = import::execute_on(
        &mut fx.cat,
        &req2,
        &plan2,
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    fx.cat
        .db_for_tests()
        .execute("DROP TRIGGER IF EXISTS fail_journal", [])?;
    fx.reopen();
    let rec = fx.recover(&Faulty::default());
    assert!(rec.unfinished.is_empty(), "{rec:?}");
    let p2 = fx
        .cat
        .photos()?
        .into_iter()
        .find(|p| p.filename == "DSCF0002.RAF")
        .expect("recovered DSCF0002.RAF");
    assert_eq!(p2.sidecars, ["JPG"]);
    Ok(())
}
