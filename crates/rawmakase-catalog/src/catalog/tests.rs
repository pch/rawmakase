use super::lightroom::import_lightroom;
use super::*;
use crate::lr_develop::{convert_develop, develop_fields};
use crate::metadata::{LangAlt, PhotoInfo, Value};
use crate::{export_settings::ExportOptions, model::recipe::Recipe, storage::Identity};
use rusqlite::{Connection, params};
pub(super) fn fixture(path: &Path) -> Result<()> {
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE AgLibraryRootFolder(id_local INTEGER, absolutePath TEXT);
        CREATE TABLE AgLibraryFolder(id_local INTEGER,rootFolder INTEGER,pathFromRoot TEXT);
        CREATE TABLE AgLibraryFile(id_local INTEGER,folder INTEGER,idx_filename TEXT,baseName TEXT,extension TEXT);
        CREATE TABLE Adobe_images(id_local INTEGER,rootFile INTEGER,captureTime TEXT,rating INTEGER,pick INTEGER,colorLabels TEXT,fileFormat TEXT,copyName TEXT,masterImage INTEGER,orientation TEXT);
        CREATE TABLE Adobe_imageDevelopSettings(image INTEGER,text TEXT);
        CREATE TABLE AgLibraryCollection(id_local INTEGER,name TEXT,parent INTEGER,creationId TEXT);
        CREATE TABLE AgLibraryCollectionImage(collection INTEGER,image INTEGER,positionInCollection TEXT);
        CREATE TABLE AgLibraryKeyword(id_local INTEGER,name TEXT,parent INTEGER);
        CREATE TABLE AgLibraryKeywordImage(image INTEGER,tag INTEGER);
        CREATE TABLE Adobe_libraryImageDevelopHistoryStep(image INTEGER,id_local INTEGER,dateCreated REAL,name TEXT,text BLOB);
        CREATE TABLE ProprietaryData(blob BLOB);
        INSERT INTO ProprietaryData VALUES(X'001122FF');
        INSERT INTO AgLibraryRootFolder VALUES(10,'/Volumes/Photos/');
        INSERT INTO AgLibraryFolder VALUES(20,10,'Trip/'),(21,10,'Trip/Day2/');
        INSERT INTO AgLibraryFile VALUES(30,20,'image.ARW','image','ARW');
        INSERT INTO Adobe_images VALUES(40,30,'2021-06-06T10:00:00',4,1,'Red','RAW','',NULL,'AB'),(41,30,'2021-06-06T10:00:00',2,-1,'Blue','RAW','B&W',40,'AB');
        INSERT INTO Adobe_imageDevelopSettings VALUES(40,'s = { Exposure2012 = 1.5 }'),(41,'s = { ConvertToGrayscale = true }');
        INSERT INTO AgLibraryCollection VALUES(50,'Travel',NULL,'com.adobe.ag.library.collection');
        INSERT INTO AgLibraryCollectionImage VALUES(50,40,'a'),(50,41,'b');
        INSERT INTO AgLibraryKeyword VALUES(59,NULL,NULL),(60,'City',59);
        INSERT INTO AgLibraryKeywordImage VALUES(40,60);")?;
    Ok(())
}
#[test]
fn lightroom_develop_defaults_leave_the_photo_unedited_but_keep_its_history() -> Result<()> {
    use crate::edits::{Origin, Start, resolve};
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("defaults.lrcat");
    fixture(&source)?;
    let db = Connection::open(&source)?;
    db.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustmentsEx;
         UPDATE Adobe_images SET orientation='CD';
         UPDATE Adobe_imageDevelopSettings SET hasDevelopAdjustmentsEx = CASE image WHEN 40 THEN -1.0 ELSE 1.0 END;
         CREATE TABLE Adobe_imageProperties(image INTEGER, propertiesString TEXT);
         INSERT INTO Adobe_imageProperties
            SELECT image, 'properties = { defaultCropLeft = 0, defaultCropTop = 0.08, defaultCropRight = 1, defaultCropBottom = 0.92 }'
            FROM Adobe_imageDevelopSettings;
         INSERT INTO Adobe_libraryImageDevelopHistoryStep VALUES
            (40, 1, 10, 'Crop Rectangle', 's = { CropLeft = 0.2 }'),
            (40, 2, 20, 'From Metadata', 's = { CropTop = 0.08, CropBottom = 0.92 }');
         CREATE TABLE Adobe_libraryImageDevelopSnapshot(id_local INTEGER, image INTEGER, name TEXT, text BLOB);
         INSERT INTO Adobe_libraryImageDevelopSnapshot VALUES (1,40,'Before reset','s = { CropLeft = 0.2 }');",
    )?;
    // Identical settings on the master and its virtual copy. Only the copy has an edit.
    let text = r#"s = { CameraProfile = "Adobe Standard", Look = { Name = "Adobe Color" }, Exposure2012 = 0, CropTop = 0.08, CropBottom = 0.92 }"#;
    db.execute("UPDATE Adobe_imageDevelopSettings SET text=?", [text])?;
    drop(db);
    let out = dir.path().join("import.rawmakase");
    import_lightroom(&Opener::for_tests(), &source, &out)?;
    let cat = Catalog::open(&out)?;
    let (master, copy) = (PhotoId(40), PhotoId(41));
    assert_eq!(cat.lightroom_develop(master)?, None);
    assert_eq!(cat.lightroom_develop(copy)?.as_deref(), Some(text));
    assert_eq!(cat.lightroom_history(master)?.len(), 2);
    assert_eq!(cat.snapshots(master)?[0].name, "Before reset");
    assert!(matches!(cat.preview_edit(master)?, PreviewEdit::None));
    assert!(matches!(
        cat.preview_edit(copy)?,
        PreviewEdit::Lightroom(..)
    ));
    assert_eq!(cat.edited(&[master, copy])?, [false, true]);
    let facts = cat.edit_facts()?;
    for photo in cat.photos()? {
        let edited = photo.id == copy;
        assert_eq!(photo.orientation, crate::lr_develop::orientation("CD"));
        assert_eq!(photo.has_lightroom_edits, edited);
        assert_eq!(photo.edited, edited);
        assert_eq!(cat.has_edit(photo.id)?, edited);
        assert_eq!(facts.get(&photo.id).is_some_and(|f| f.adjusted), edited);
    }
    let record = cat.edit_record(master)?;
    let defaults = crate::raw_defaults::brighter_defaults();
    let metadata = crate::camera_data::Metadata {
        camera_crop: Some([0., 0.08, 1., 0.92]),
        ..Default::default()
    };
    let path = dir.path().join("image.ARW");
    let now = resolve(&record, &path, &metadata, &[], &defaults)?;
    let later = Start::capture(&record, &path, defaults.into())?.resolve(&metadata, &[])?;
    assert_eq!(now.origin, Origin::Defaults);
    assert_eq!(now.recipe.exposure, 0.7);
    assert_eq!(now.recipe.rotation, 2);
    assert_eq!(
        now.recipe.crop,
        crate::model::orientation::turned_crop(metadata.camera_crop.unwrap(), 2)
    );
    let converted = resolve(
        &cat.edit_record(copy)?,
        &path,
        &metadata,
        &[],
        &Default::default(),
    )?;
    assert_eq!(converted.origin, Origin::Lightroom);
    assert_eq!(converted.recipe.rotation, 2);
    assert_eq!(later.recipe, now.recipe);
    Ok(())
}

#[test]
fn lightroom_develop_keeps_user_crops_but_not_the_cameras_starting_crop() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("crops.lrcat");
    fixture(&source)?;
    let db = Connection::open(&source)?;
    db.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustmentsEx;
         CREATE TABLE Adobe_imageProperties(image INTEGER, propertiesString TEXT);",
    )?;
    let wide = "properties = { defaultCropLeft = 0.0, defaultCropTop = 0.08, defaultCropRight = 1, defaultCropBottom = 0.92, loupeFocusPoint = { x = 0.1 } }";
    let strip = "s = { CropTop = 0.0800001, CropBottom = 0.92 }";
    let whole = "s = { CropLeft = 0, CropTop = 0, CropRight = 1, CropBottom = 1, CropAngle = 0 }";
    let cases = [
        (strip, Some(wide), false),
        (
            "s = { HasCrop = true, CropLeft = 0, CropTop = 0.08, CropRight = 1, CropBottom = 0.92 }",
            Some(wide),
            false,
        ),
        (strip, None, true),
        (strip, Some("properties = { defaultCropTop = 0.08 }"), true),
        (strip, Some("broken"), true),
        (
            strip,
            Some(
                "properties = { defaultCropLeft = 0, defaultCropTop = NaN, defaultCropRight = 1, defaultCropBottom = 0.92 }",
            ),
            true,
        ),
        (
            "s = { CropTop = 0.081, CropBottom = 0.92 }",
            Some(wide),
            true,
        ),
        ("s = { CropAngle = -2.5 }", None, true),
        (
            "s = { CropLeft = 0.1, CropRight = 0.9, CropAngle = 1 }",
            None,
            true,
        ),
        ("s = { CropLeft = 0.2, CropTop = 0.3 }", None, true),
        ("s = { Exposure2012 = 0 }", Some(wide), true),
        ("s = { Exposure2012 = 0 }", Some("properties = { }"), false),
        ("s = { Exposure2012 = }", Some(wide), true),
        (whole, None, false),
        (whole, Some("properties = { }"), false),
        ("s = { HasCrop = false }", Some(wide), true),
        (whole, Some(wide), true),
        (
            "s = { HasCrop = false, CropLeft = 0.2, CropAngle = 4 }",
            None,
            false,
        ),
        (
            "s = { HasCrop = false, CropLeft = 0.1, CropTop = 0, CropRight = 0.9, CropBottom = 1 }",
            None,
            true,
        ),
        ("s = { HasCrop = true }", None, true),
        ("s = { CropTop = NaN }", None, true),
        ("s = { CropAngle = inf }", None, true),
        ("s = { bad", None, true),
    ];
    for (index, (text, properties, _)) in cases.iter().enumerate() {
        let id = 42 + index as i64;
        db.execute(
            "INSERT INTO Adobe_images(id_local,rootFile,masterImage) VALUES (?,30,40)",
            [id],
        )?;
        db.execute(
            "INSERT INTO Adobe_imageDevelopSettings VALUES (?,?,-1)",
            params![id, text],
        )?;
        db.execute(
            "INSERT INTO Adobe_imageProperties VALUES (?,?)",
            params![id, properties],
        )?;
    }
    // Unreadable properties aren't evidence that full frame is the default.
    db.execute(
        "UPDATE Adobe_imageDevelopSettings SET text=?, hasDevelopAdjustmentsEx=-1 WHERE image=40",
        [whole],
    )?;
    db.execute(
        "INSERT INTO Adobe_imageProperties VALUES (40, CAST(X'FF' AS TEXT))",
        [],
    )?;
    drop(db);
    let out = dir.path().join("import.rawmakase");
    import_lightroom(&Opener::for_tests(), &source, &out)?;
    let cat = Catalog::open(&out)?;
    assert_eq!(cat.lightroom_develop(PhotoId(40))?.as_deref(), Some(whole));
    for (index, (text, properties, keep)) in cases.into_iter().enumerate() {
        let id = PhotoId(42 + index as i64);
        assert_eq!(
            cat.lightroom_develop(id)?.as_deref(),
            keep.then_some(text),
            "{text}, {properties:?}"
        );
    }
    Ok(())
}

#[test]
fn lightroom_develop_keeps_full_frame_when_properties_are_unavailable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("full-frame.lrcat");
    fixture(&source)?;
    Connection::open(&source)?.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustmentsEx;
         UPDATE Adobe_imageDevelopSettings SET hasDevelopAdjustmentsEx=-1, text=CASE image
             WHEN 40 THEN 's = { CropLeft = 0, CropTop = 0, CropRight = 1, CropBottom = 1 }'
             ELSE 's = { HasCrop = false }' END;
         INSERT INTO Adobe_images(id_local,rootFile,masterImage) VALUES (42,30,40);
         INSERT INTO Adobe_imageDevelopSettings VALUES (42,'s = { Exposure2012 = 0 }',-1);",
    )?;
    for (name, change, keep) in [
        ("no-table", "", true),
        (
            "no-column",
            "CREATE TABLE Adobe_imageProperties(image INTEGER)",
            true,
        ),
        (
            "no-row",
            "ALTER TABLE Adobe_imageProperties ADD COLUMN propertiesString TEXT",
            false,
        ),
    ] {
        Connection::open(&source)?.execute_batch(change)?;
        let out = dir.path().join(format!("{name}.rawmakase"));
        import_lightroom(&Opener::for_tests(), &source, &out)?;
        let cat = Catalog::open(&out)?;
        assert_eq!(
            cat.edited(&[PhotoId(40), PhotoId(41), PhotoId(42)])?,
            [keep; 3],
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn lightroom_develop_preserves_uncertain_flags_and_uses_one_settings_row() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("flags.lrcat");
    fixture(&source)?;
    Connection::open(&source)?.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustments;
         UPDATE Adobe_imageDevelopSettings SET hasDevelopAdjustments=0;",
    )?;
    let legacy = dir.path().join("legacy.rawmakase");
    import_lightroom(&Opener::for_tests(), &source, &legacy)?;
    assert_eq!(
        Catalog::open(&legacy)?.edited(&[PhotoId(40), PhotoId(41)])?,
        [true, true]
    );

    // A TEXT column would compare equal to -1 under SQLite's affinity rules.
    Connection::open(&source)?.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustmentsEx TEXT;
         UPDATE Adobe_imageDevelopSettings SET hasDevelopAdjustmentsEx='-1';",
    )?;
    let strings = dir.path().join("strings.rawmakase");
    import_lightroom(&Opener::for_tests(), &source, &strings)?;
    assert!(Catalog::open(&strings)?.has_edit(PhotoId(40))?);

    // More than one batch. The first record wins, even when a later one has a different flag.
    Connection::open(&source)?.execute_batch(
        "ALTER TABLE Adobe_imageDevelopSettings DROP COLUMN hasDevelopAdjustmentsEx;
         ALTER TABLE Adobe_imageDevelopSettings ADD COLUMN hasDevelopAdjustmentsEx;
         CREATE TABLE Adobe_imageProperties(image INTEGER, propertiesString TEXT);
         UPDATE Adobe_imageDevelopSettings SET text='s = { CropTop = 0.2 }', hasDevelopAdjustmentsEx=-1 WHERE image=41;
         WITH RECURSIVE ids(n) AS (VALUES(42) UNION ALL SELECT n+1 FROM ids WHERE n<300)
         INSERT INTO Adobe_images(id_local,rootFile,masterImage) SELECT n,30,40 FROM ids;
         INSERT INTO Adobe_imageDevelopSettings
             SELECT id_local, 's = { Exposure2012 = 0 }', NULL,
                    CASE id_local % 4 WHEN 0 THEN -1 WHEN 1 THEN 0 WHEN 2 THEN 1 ELSE 7 END
             FROM Adobe_images WHERE id_local>=42;
         INSERT INTO Adobe_imageDevelopSettings VALUES (300, 's = { Exposure2012 = 2 }', NULL, 1);
         INSERT INTO Adobe_imageDevelopSettings VALUES (42, 's = {}', NULL, -1);
         INSERT INTO Adobe_images(id_local,rootFile,masterImage) VALUES (301,30,40);
         INSERT INTO Adobe_imageDevelopSettings VALUES (301,NULL,NULL,1),(301,'s = {}',NULL,1);",
    )?;
    let out = dir.path().join("import.rawmakase");
    import_lightroom(&Opener::for_tests(), &source, &out)?;
    let cat = Catalog::open(&out)?;
    assert!(cat.has_edit(PhotoId(40))?); // NULL flag
    assert!(cat.has_edit(PhotoId(41))?); // The crop differs from the full frame.
    assert_eq!(cat.lightroom_develop(PhotoId(301))?, None);
    for id in 42..=300 {
        assert_eq!(
            cat.lightroom_develop(PhotoId(id))?.as_deref(),
            (id % 4 != 0).then_some("s = { Exposure2012 = 0 }"),
            "photo {id}"
        );
    }
    Ok(())
}

#[test]
fn lightroom_folder_stacks_are_imported_with_their_top_and_collapse() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("stacks.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        // As Lightroom Classic 13 has them: the top at position 1, positions
        // as text or numbers, and collapse kept on the stack.
        db.execute_batch(
            "CREATE TABLE AgLibraryFolderStack(id_local INTEGER PRIMARY KEY,id_global UNIQUE NOT NULL,collapsed INTEGER NOT NULL DEFAULT 0,text NOT NULL DEFAULT '');
             CREATE TABLE AgLibraryFolderStackImage(id_local INTEGER PRIMARY KEY,collapsed INTEGER NOT NULL DEFAULT 0,image INTEGER NOT NULL DEFAULT 0,position NOT NULL DEFAULT '',stack INTEGER NOT NULL DEFAULT 0);
             INSERT INTO AgLibraryFile VALUES(31,20,'other.ARW','other','ARW'),(32,20,'third.ARW','third','ARW');
             INSERT INTO Adobe_images VALUES(42,31,'2021-06-06T10:00:01',0,0,'','RAW','',NULL,'AB'),(43,32,'2021-06-06T10:00:02',0,0,'','RAW','',NULL,'AB');
             INSERT INTO AgLibraryFolderStack VALUES(70,'A',1,''),(71,'B',0,''),(72,'C',0,'');
             INSERT INTO AgLibraryFolderStackImage VALUES(1,1,40,'2',70),(2,1,42,'1',70),(3,1,41,'3',70),
                 (4,0,43,1,71),(5,0,999,2,71);",
        )?;
    }
    let destination = d.path().join("stacks.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    assert_eq!(
        cat.stack_of(PhotoId(40))?,
        [PhotoId(42), PhotoId(40), PhotoId(41)]
    );
    assert!(cat.stack_places()?[&PhotoId(42)].collapsed);
    // A stack whose other photo isn't in the catalog is none.
    assert!(cat.stack_of(PhotoId(43))?.is_empty());
    let stacks: i64 = cat
        .db_for_tests()
        .query_row("SELECT count(*) FROM stacks", [], |r| r.get(0))?;
    assert_eq!(stacks, 2);
    Ok(())
}
#[test]
fn lightroom_original_filenames_become_import_facts() -> Result<()> {
    let d = tempfile::tempdir()?;
    // A catalog without the column gives no facts: none is invented.
    let source = d.path().join("old.lrcat");
    fixture(&source)?;
    let destination = d.path().join("old.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    assert_eq!(
        Catalog::open(&destination)?.import_facts(PhotoId(40))?,
        None
    );
    // Lightroom Classic's: the name the file had when Lightroom imported
    // it, for the master only (a virtual copy reads its master's).
    let source = d.path().join("renamed.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "ALTER TABLE AgLibraryFile ADD COLUMN originalFilename TEXT;
             UPDATE AgLibraryFile SET originalFilename='DSCF0001.RAF' WHERE id_local=30;
             INSERT INTO AgLibraryFile VALUES(31,20,'other.ARW','other','ARW',NULL),(32,20,'third.ARW','third','ARW','');
             INSERT INTO Adobe_images VALUES(42,31,'',0,0,'','RAW','',NULL,'AB'),(43,32,'',0,0,'','RAW','',NULL,'AB');",
        )?;
    }
    let destination = d.path().join("renamed.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    assert_eq!(
        cat.import_facts(PhotoId(40))?,
        Some(("DSCF0001.RAF".into(), None, None, false))
    );
    for id in [41, 42, 43] {
        assert_eq!(cat.import_facts(PhotoId(id))?, None, "{id}");
    }
    Ok(())
}
#[test]
fn lightroom_metadata_preserves_all_labels_flags_and_unrated_photos() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("metadata.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute(
            "UPDATE Adobe_images SET rating=NULL,pick=NULL,colorLabels=NULL WHERE id_local=40",
            [],
        )?;
        for (i, label) in [
            "Red",
            "Yellow",
            "Green",
            "Blue",
            "Purple",
            "Client approved",
            "Czerwony",
        ]
        .iter()
        .enumerate()
        {
            db.execute("INSERT INTO Adobe_images VALUES(?,30,'2021-06-06T10:00:00',?,?,?,'RAW','Virtual',40,'AB')",
                    params![100 + i as i64, (i % 6) as f64, (i as i32 % 3 - 1) as f64, label])?;
        }
    }
    let original = std::fs::read(&source)?;
    let destination = d.path().join("metadata.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let mut cat = Catalog::open(&destination)?;
    let photos = cat.photos()?;
    let unrated = photos.iter().find(|p| p.id == PhotoId(40)).unwrap();
    assert_eq!(
        (unrated.rating, unrated.flag, unrated.label.as_str()),
        (0, 0, "")
    );
    for (i, label) in [
        "Red",
        "Yellow",
        "Green",
        "Blue",
        "Purple",
        "Client approved",
        "Czerwony",
    ]
    .iter()
    .enumerate()
    {
        let photo = photos
            .iter()
            .find(|p| p.id == PhotoId(100 + i as i64))
            .unwrap();
        assert_eq!(
            (photo.rating, photo.flag, photo.label.as_str()),
            ((i % 6) as i32, i as i32 % 3 - 1, *label)
        );
    }
    cat.set_metadata(PhotoId(100), 5, 1, "Purple")?;
    assert!(cat.set_metadata(PhotoId(100), 6, 1, "Red").is_err());
    assert!(cat.set_metadata(PhotoId(100), 0, 2, "Red").is_err());
    assert!(cat.set_metadata(PhotoId(9999), 0, 0, "").is_err());
    drop(cat);
    let reopened = Catalog::open(&destination)?;
    let photos = reopened.photos()?;
    let edited = photos.iter().find(|p| p.id == PhotoId(100)).unwrap();
    assert_eq!(
        (edited.rating, edited.flag, edited.label.as_str()),
        (5, 1, "Purple")
    );
    assert_eq!(
        photos.iter().find(|p| p.id == PhotoId(40)).unwrap().rating,
        0
    );
    assert_eq!(
        photos.iter().find(|p| p.id == PhotoId(101)).unwrap().label,
        "Yellow"
    );
    assert_eq!(std::fs::read(&source)?, original);
    Ok(())
}
#[test]
fn an_import_keeps_no_copy_of_the_lightroom_catalog() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source.lrcat");
    fixture(&source)?;
    let size = std::fs::metadata(&source)?.len();
    let output = dir.path().join("Photos.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &output)?;
    let cat = Catalog::open(&output)?;
    let (path, original_size, archive): (String, i64, Vec<u8>) = cat.db_for_tests().query_row(
        "SELECT path, original_size, original_catalog FROM sources",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(path, source.to_string_lossy());
    assert_eq!(original_size as u64, size);
    assert!(archive.is_empty());
    assert_eq!(cat.photos()?.len(), 2);
    Ok(())
}
#[test]
fn import_is_lossless_atomic_and_virtual_copies_are_independent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source.lrcat");
    fixture(&source)?;
    let bytes = std::fs::read(&source)?;
    let identity = Identity::read(&source)?;
    let output = dir.path().join("Photos.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &output)?;
    assert_eq!(identity, Identity::read(&source)?);
    assert_eq!(bytes, std::fs::read(&source)?);
    let mut cat = Catalog::open(&output)?;
    let photos = cat.photos()?;
    assert_eq!(photos.len(), 2);
    assert_eq!(photos[0].rating, 4);
    assert_eq!(photos[0].keywords, ["City"]);
    assert_eq!(photos[1].copy_name, "B&W");
    assert_eq!(cat.collection_members(CollectionId(50))?.len(), 2);
    let local = dir.path().join("local");
    std::fs::create_dir(&local)?;
    std::fs::write(local.join("image.ARW"), b"synthetic raw identity")?;
    cat.relink_folder(FolderId(20), &local)?;
    assert_eq!(
        cat.folders()?
            .iter()
            .find(|f| f.id == FolderId(21))
            .unwrap()
            .path,
        local.join("Day2/")
    );
    let p = cat.photos()?[0].path.clone();
    let edit = Recipe {
        exposure: 1.25,
        ..Default::default()
    };
    cat.save_edit(
        PhotoId(40),
        &p,
        &crate::storage::Identity::read(&p)?,
        &edit,
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    assert_eq!(cat.load_edit(PhotoId(40), &p)?.unwrap().recipe, edit);
    assert!(cat.load_edit(PhotoId(41), &p)?.is_none());
    assert!(!super::legacy_sidecar::sidecar_path(&p).exists());
    cat.set_metadata(PhotoId(41), 5, 1, "Purple")?;
    assert_eq!(cat.photos()?[0].rating, 4);
    assert_eq!(cat.photos()?[1].rating, 5);
    std::fs::write(&p, b"changed raw")?;
    assert!(cat.load_edit(PhotoId(40), &p).is_err());
    assert!(
        cat.save_edit(
            PhotoId(40),
            &p,
            &crate::storage::Identity::read(&p)?,
            &edit,
            &ExportOptions::default(),
            crate::catalog::HistoryUpdate::Keep
        )
        .is_err()
    );
    let size = output.metadata()?.len();
    assert!(import_lightroom(&crate::catalog::Opener::for_tests(), &source, &output).is_err());
    assert_eq!(size, output.metadata()?.len());
    assert_eq!(bytes, std::fs::read(&source)?);
    Ok(())
}
#[test]
fn bad_imports_leave_no_destination_and_future_catalogs_are_rejected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("bad.lrcat");
    std::fs::write(&source, b"not sqlite")?;
    let dest = dir.path().join("bad.rawmakase");
    assert!(import_lightroom(&crate::catalog::Opener::for_tests(), &source, &dest).is_err());
    assert!(!dest.exists());
    std::fs::remove_file(&source)?;
    fixture(&source)?;
    std::fs::write(dir.path().join("bad.lrcat-wal"), b"active")?;
    assert!(import_lightroom(&crate::catalog::Opener::for_tests(), &source, &dest).is_err());
    assert!(!dest.exists());
    std::fs::remove_file(dir.path().join("bad.lrcat-wal"))?;
    let db = Connection::open(&source)?;
    db.execute(
        "INSERT INTO Adobe_images(id_local,rootFile) VALUES(99,999)",
        [],
    )?;
    drop(db);
    assert!(import_lightroom(&crate::catalog::Opener::for_tests(), &source, &dest).is_err());
    assert!(!dest.exists());
    let cat = Catalog::create(&dest)?;
    cat.db_for_tests()
        .execute_batch("PRAGMA user_version=999")?;
    drop(cat);
    assert!(Catalog::open(&dest).is_err());
    Ok(())
}
#[test]
fn folder_import_is_idempotent_and_does_not_touch_photos() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("test.RAF"), b"test")?;
    std::fs::write(photos.join("note.txt"), b"ignore")?;
    // macOS AppleDouble metadata written on exFAT/FAT drives.
    std::fs::write(photos.join("._test.RAF"), b"metadata")?;
    let mut cat = Catalog::create(&d.path().join("new.rawmakase"))?;
    assert_eq!(cat.add_folder(&photos)?, 1);
    assert_eq!(cat.add_folder(&photos)?, 0);
    assert_eq!(cat.photos()?.len(), 1);
    assert_eq!(std::fs::read(photos.join("test.RAF"))?, b"test");
    Ok(())
}
#[test]
fn lightroom_table_parser_never_executes_and_reports_unsupported_edits() -> Result<()> {
    let text = r#"s = { Exposure2012 = 1.25, Contrast2012 = 15, ConvertToGrayscale = true, ToneCurvePV2012 = { 0, 12, 255, 255 }, PerspectiveUpright = 1, RetouchInfo = { { x = 0.5, y = 0.4 } }, CameraProfile = "Missing, {profile}" }"#;
    let (r, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert_eq!(r.exposure, 1.25);
    assert!(r.effects.monochrome);
    assert_eq!(r.curve.points[0], [0., 12. / 255.]);
    assert!(w.iter().any(|s| s.contains("Missing")));
    assert!(w.iter().any(|s| s.contains("PerspectiveUpright")));
    // An incomplete spot is reported, not rendered.
    assert!(w.iter().any(|s| s.starts_with("Spot 1")), "{w:?}");
    assert!(r.retouch.is_empty());
    assert!(
        convert_develop(
            "s = { Exposure2012 = os.execute(\"bad\") }",
            &crate::camera_data::Metadata::default(),
            &[],
            None
        )
        .is_err()
    );
    assert!(develop_fields("s = { a = 1, a = 2 }").is_err());
    // With the corrections Lightroom stores, Upright imports.
    let text = r#"s = { PerspectiveUpright = 1, UprightTransformCount = 2, UprightTransform_0 = "1,0,0,0,1,0,0,0,1", UprightTransform_1 = "1.01,0,0,0,1.01,0,0.002,0,1" }"#;
    let (r, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.upright.corrections[1][6], 0.002);
    Ok(())
}
#[test]
fn lightroom_jpeg_edits_import_with_embedded_and_relative_white_balance() -> Result<()> {
    let m = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    };
    let profiles = crate::camera_profiles::ProfileLibrary::none()
        .installed(&m)
        .0;
    // A synthetic record, shaped as Lightroom stores a JPEG's Develop settings.
    let text = r#"s = { CameraProfile = "Embedded", Exposure2012 = 0.5, IncrementalTemperature = 25, IncrementalTint = -10, ProcessVersion = "15.4", WhiteBalance = "Custom" }"#;
    let (r, w) = convert_develop(text, &m, &profiles, None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.exposure, 0.5);
    assert_eq!((r.incremental_temperature, r.incremental_tint), (25., -10.));
    assert_eq!(r.wb, [1.; 3]);
    assert!(r.profile.as_ref().is_some_and(|p| p.is_embedded()));
    Ok(())
}
#[test]
fn lightroom_point_colors_import() -> Result<()> {
    let m = crate::camera_data::Metadata::default();
    let swatch = "0.425300, 0.729800, 0.603400, 0.500000, -0.300000, 0.200000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.549800, 0.909800, 1.000000, 0.072700, 0.622700, 0.982700, 1.000000";
    let text = format!(
        r#"s = {{ ColorVariance = {{ 0.4 }}, PointColors = {{ "{swatch}" }}, Exposure2012 = 0.5 }}"#
    );
    let (r, w) = convert_develop(&text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.point_colors.len(), 1);
    assert_eq!(r.point_colors[0].shift, [0.5, -0.3, 0.2]);
    assert_eq!(r.point_colors[0].variance, 0.4);
    // The same as bare numbers, and Lightroom's empty list.
    let text = format!("s = {{ PointColors = {{ {swatch} }} }}");
    assert_eq!(
        convert_develop(&text, &m, &[], None)?.0.point_colors,
        r.point_colors
            .iter()
            .map(|p| crate::model::point_color::PointColor { variance: 0., ..*p })
            .collect::<Vec<_>>()
    );
    let (r, w) = convert_develop(
        "s = { PointColors = {  }, ColorVariance = {  } }",
        &m,
        &[],
        None,
    )?;
    assert!(w.is_empty(), "{w:?}");
    assert!(r.point_colors.is_empty());
    Ok(())
}
#[test]
fn lightroom_auto_grayscale_mix_imports_like_a_sidecar() -> Result<()> {
    let m = crate::camera_data::Metadata::default();
    // Lightroom stores the mix it resolved, which renders as Camera Raw does.
    let text = r#"s = { ConvertToGrayscale = true, AutoGrayscaleMix = true, GrayMixerRed = -12, GrayMixerBlue = 30 }"#;
    let (r, w) = convert_develop(text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert!(r.effects.monochrome);
    assert_eq!(r.effects.gray_mix[0], -12. * 0.01);
    assert_eq!(r.effects.gray_mix[5], 30. * 0.01);
    // Without stored values or the photo, the default mix is kept.
    let text = r#"s = { ConvertToGrayscale = true, AutoGrayscaleMix = true, Exposure2012 = 0.5 }"#;
    let (r, w) = convert_develop(text, &m, &[], None)?;
    assert!(r.effects.monochrome);
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.effects.gray_mix, Recipe::default().effects.gray_mix);
    assert!(w.is_empty(), "{w:?}");
    // With a monochrome default profile, Auto is still judged with its stored mix.
    let m = crate::camera_data::Metadata {
        model: "Synthetic".into(),
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let mut profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
        .unwrap()
        .with_test_tables();
    profile.name = "Adobe Color".into();
    profile.camera = "Synthetic".into();
    profile.enhanced.as_mut().unwrap().monochrome = true;
    let profiles = [std::sync::Arc::new(profile)];
    let text = r#"s = { AutoGrayscaleMix = true, GrayMixerRed = -12 }"#;
    let (r, w) = convert_develop(text, &m, &profiles, None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.effects.gray_mix[0], -12. * 0.01);
    // Without Auto, a malformed channel does not take the others with it.
    for auto in ["", "AutoGrayscaleMix = false, "] {
        let text = format!(
            "s = {{ {auto}ConvertToGrayscale = true, GrayMixerRed = -12, GrayMixerBlue = 300 }}"
        );
        let (r, w) = convert_develop(&text, &crate::camera_data::Metadata::default(), &[], None)?;
        assert_eq!(r.effects.gray_mix[0], -12. * 0.01);
        assert_eq!(w.len(), 1, "{w:?}");
    }
    Ok(())
}
#[test]
fn named_white_balance_keeps_lightroom_temperature_and_tint() -> Result<()> {
    let m = crate::camera_data::Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    // Lightroom stores the resolved values with the preset's name.
    let text =
        r#"s = { WhiteBalance = "Tungsten", Temperature = 2850, Tint = 0, Exposure2012 = 0.5 }"#;
    let (r, w) = convert_develop(text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!((r.temperature, r.tint), (2850., 0.));
    let text = r#"s = { WhiteBalance = "Fluorescent", Temperature = 3900, Tint = 18 }"#;
    let (r, w) = convert_develop(text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!((r.temperature, r.tint), (3900., 18.));
    // A name Lightroom does not use is still reported.
    let text = r#"s = { WhiteBalance = "Moonlight", Temperature = 4100, Tint = 5 }"#;
    let (_, w) = convert_develop(text, &m, &[], None)?;
    assert!(w.iter().any(|s| s.contains("Moonlight")), "{w:?}");
    Ok(())
}
#[test]
fn lightroom_panel_switches_import_and_bypass_only_their_panels() -> Result<()> {
    use crate::model::panels::{Panel, PanelState};
    let m = crate::camera_data::Metadata::default();
    // Lightroom stores every switch, on or off, with each edit.
    let all_on: Vec<String> = Panel::ALL
        .iter()
        .flat_map(|p| p.lightroom_keys())
        .map(|key| format!("{key} = true"))
        .collect();
    let text = format!("s = {{ Exposure2012 = 0.5, {} }}", all_on.join(", "));
    let (r, w) = convert_develop(&text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert!(r.panels.all_on());
    let text = r#"s = { EnableDetail = false, EnableEffects = false, EnableToneCurve = true, Sharpness = 40, PostCropVignetteAmount = -30, GrainAmount = 20, Exposure2012 = 0.5 }"#;
    let (r, w) = convert_develop(text, &m, &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.panels.state(Panel::Detail), PanelState::Off);
    assert_eq!(r.panels.state(Panel::Effects), PanelState::Off);
    assert_eq!(r.panels.state(Panel::ToneCurve), PanelState::On);
    // The settings are kept, and render as if at their defaults.
    assert!((r.sharpening - 40. / 150.).abs() < 1e-6);
    assert!((r.effects.vignette + 0.3).abs() < 1e-6);
    let shown = r.as_rendered();
    assert_eq!(shown.sharpening, 0.);
    assert_eq!(shown.effects.vignette, 0.);
    assert_eq!(shown.effects.grain, 0.);
    assert_eq!(shown.exposure, 0.5);
    Ok(())
}
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn lightroom_edits_fall_back_to_rawmakase_profiles() -> Result<()> {
    use crate::camera_profiles::open;
    let m = crate::camera_data::Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2.0198677, 1., 1.8874172],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let profiles: Vec<_> = [open::standard(&m), open::color(&m)]
        .into_iter()
        .flatten()
        .map(std::sync::Arc::new)
        .collect();
    for (asked, used) in [
        ("Adobe Standard", open::STANDARD),
        ("Adobe Color", open::COLOR),
    ] {
        let text = format!(r#"s = {{ Exposure2012 = 0.5, CameraProfile = "{asked}" }}"#);
        let (r, w) = convert_develop(&text, &m, &profiles, None)?;
        assert_eq!(r.exposure, 0.5);
        assert_eq!(r.profile.as_ref().unwrap().name, used);
        assert!(w.iter().any(|s| s.contains(used)), "{w:?}");
    }
    // Lightroom writes Adobe Color as a look over Adobe Standard.
    let text = r#"s = { Exposure2012 = 0.5, CameraProfile = "Adobe Standard", Look = { Name = "Adobe Color", Amount = 1 } }"#;
    let (r, w) = convert_develop(text, &m, &profiles, None)?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.profile.as_ref().unwrap().name, open::COLOR);
    assert!(w.iter().any(|s| s.contains(open::COLOR)), "{w:?}");
    // Other Adobe looks aren't substituted: the look is reported, and the rest of
    // the edit applies over the base profile's fallback.
    let text = r#"s = { Exposure2012 = 0.5, CameraProfile = "Adobe Standard", Look = { Name = "Adobe Vivid", Amount = 1 } }"#;
    let (r, w) = convert_develop(text, &m, &profiles, None)?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.profile.as_ref().unwrap().name, open::STANDARD);
    assert!(w.iter().any(|s| s.contains("Adobe Vivid")), "{w:?}");
    // The look's own `ConvertToGrayscale`, in the settings the catalog stores with it,
    // sets the Treatment, as in Camera Raw (#666); a look that isn't available
    // leaves the photo's own flag.
    let look = |name: &str, flag: &str| {
        format!(
            r#"s = {{ ConvertToGrayscale = true, CameraProfile = "Adobe Standard", Look = {{ Name = "{name}", Amount = 1, Parameters = {{ ConvertToGrayscale = {flag}, ProcessVersion = "11.0" }} }} }}"#
        )
    };
    let (r, _) = convert_develop(&look("Adobe Color", "false"), &m, &profiles, None)?;
    assert_eq!(r.profile.as_ref().unwrap().name, open::COLOR);
    assert!(!r.effects.monochrome);
    let (r, _) = convert_develop(&look("Adobe Vivid", "false"), &m, &profiles, None)?;
    assert!(r.effects.monochrome);
    // Settings that can't be read leave the photo's flag rather than failing the edit.
    let (r, _) = convert_develop(
        &look("Adobe Color", "false, Bad-Key = 1"),
        &m,
        &profiles,
        None,
    )?;
    assert_eq!(r.profile.as_ref().unwrap().name, open::COLOR);
    assert!(r.effects.monochrome);
    Ok(())
}
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn profile_amount_imports_for_looks_that_have_one() -> Result<()> {
    use crate::camera_profiles::{CameraProfile, open};
    let m = crate::camera_data::Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2.0198677, 1., 1.8874172],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let profiles: Vec<_> = [
        open::standard(&m),
        open::color(&m),
        Some(CameraProfile::creative_for_test(&m)),
    ]
    .into_iter()
    .flatten()
    .map(std::sync::Arc::new)
    .collect();
    let edit = |look: &str, amount: &str| {
        convert_develop(
            &format!(
                r#"s = {{ Exposure2012 = 0.5, CameraProfile = "Adobe Standard", Look = {{ Name = "{look}", Amount = {amount} }} }}"#
            ),
            &m,
            &profiles,
            None,
        )
    };
    let amount_warning = |w: &[String]| w.iter().any(|s| s.contains("Profile Amount"));
    // A look with an Amount renders at it, 0% included, with nothing to report.
    for (amount, expected) in [("0", 0.), ("0.5", 0.5), ("1.5", 1.5), ("2", 2.)] {
        let (r, w) = edit("Test Creative", amount)?;
        assert_eq!(r.exposure, 0.5);
        assert_eq!(r.profile.as_ref().unwrap().name, "Test Creative");
        assert_eq!(r.profile_amount, expected);
        assert!(!amount_warning(&w), "{amount}: {w:?}");
    }
    // A look without one (Adobe Color here falls back to RAWmakase Color) renders
    // at 100%, as Lightroom does.
    let (r, _) = edit("Adobe Color", "0.5")?;
    assert_eq!(r.profile.as_ref().unwrap().name, open::COLOR);
    assert_eq!(r.profile_amount, 1.);
    // An amount outside 0–200% is reported, and the rest still applies at 100%.
    let (r, w) = edit("Test Creative", "2.5")?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.profile_amount, 1.);
    assert!(amount_warning(&w), "{w:?}");
    Ok(())
}
#[test]
fn lightroom_history_text_decodes_plain_and_compressed() {
    use std::io::Write;
    let text = "s = { Exposure2012 = 0.5 }";
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(text.as_bytes()).unwrap();
    let mut blob = (text.len() as u32).to_be_bytes().to_vec();
    blob.extend(z.finish().unwrap());
    assert_eq!(
        super::lightroom::history::decode_history_text(&blob).as_deref(),
        Some(text)
    );
    assert_eq!(
        super::lightroom::history::decode_history_text(text.as_bytes()).as_deref(),
        Some(text)
    );
    // An `x` where the stream would start doesn't make text compressed.
    for text in [
        "\u{feff}<x:xmpmeta/>",
        "<!--x --><x:xmpmeta/>",
        "<!--x^--><x:xmpmeta/>",
    ] {
        assert_eq!(
            super::lightroom::history::decode_history_text(text.as_bytes()).as_deref(),
            Some(text)
        );
    }
}
#[test]
fn lightroom_history_text_is_bounded_by_its_declared_length() {
    use std::io::Write;
    /// A zlib stream over `len` bytes of zeroes: small input, large output.
    fn bomb(declared: u32, len: usize) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&vec![0u8; len]).unwrap();
        let mut blob = declared.to_be_bytes().to_vec();
        blob.extend(z.finish().unwrap());
        blob
    }
    let decode = super::lightroom::history::decode_history_text;
    // A length past the cap is refused without decompressing anything.
    assert!(decode(&bomb(0xffff_ffff, 64)).is_none());
    // A declared length inside the cap bounds the read, and a stream that expands
    // past it is refused rather than read cut short.
    assert!(decode(&bomb(8, 1 << 20)).is_none());
    assert_eq!(
        decode(&bomb(8, 8)).as_deref(),
        Some("\0".repeat(8).as_str())
    );
}
#[test]
fn process_version_2010_edits_convert_their_basic_controls() -> Result<()> {
    let text = r#"s = { ProcessVersion = "5.7", Exposure = 0.75, Contrast = 40, Brightness = 50, Clarity = 0 }"#;
    let (r, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert_eq!(r.exposure, 0.75);
    assert!((r.contrast - 0.2).abs() < 1e-6, "{}", r.contrast);
    assert!(w.is_empty(), "{w:?}");
    // With 2012 keys present the legacy ones are ignored.
    let text = r#"s = { ProcessVersion = "11.0", Exposure = 0.75, Exposure2012 = 0.25 }"#;
    let (r, _) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert_eq!(r.exposure, 0.25);
    Ok(())
}
#[test]
fn bitmaps_are_stored_once_by_hash() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut catalog = Catalog::create(&d.path().join("bitmaps.rawmakase"))?;
    let bitmap = crate::storage::bitmaps::Bitmap {
        width: 4,
        height: 2,
        channels: 1,
        depth: 1,
        data: vec![0, 64, 128, 255, 1, 2, 3, 4],
    };
    let hash = catalog.put_bitmap(&bitmap)?;
    assert_eq!(catalog.put_bitmap(&bitmap)?, hash);
    assert_eq!(catalog.bitmap(&hash)?, Some(bitmap));
    assert_eq!(catalog.bitmap("missing")?, None);
    Ok(())
}
#[test]
fn catalog_keeps_spots_and_masks_out_of_the_recipe_column() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let mut c = Catalog::create(&d.path().join("local.rawmakase"))?;
    c.add_folder(&photos)?;
    let id = c.photos()?[0].id;
    let mut r = Recipe::default();
    r.masks.push(crate::model::masks::MaskGroup {
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.2, 0.1],
                angle: 0.,
                feather: 0.5,
            },
        )],
        adjust: crate::model::masks::LocalAdjust {
            shadows: 0.5,
            ..Default::default()
        },
        ..Default::default()
    });
    let unedited = c.edit_stamp(id)?;
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &r,
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    // The stamp follows the edit, masks included.
    let edited = c.edit_stamp(id)?;
    assert_ne!(edited, unedited);
    let column: String =
        c.db_for_tests()
            .query_row("SELECT recipe FROM photos WHERE id=?", [id.0], |row| {
                row.get(0)
            })?;
    assert!(!column.contains("masks"));
    assert_eq!(c.load_edit(id, &photo)?.unwrap().recipe, r);
    assert_eq!(
        c.preview_edit(id)?,
        crate::catalog::PreviewEdit::Saved(Ok(Box::new(r.clone())))
    );
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &Recipe::default(),
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    assert!(c.load_edit(id, &photo)?.unwrap().recipe.masks.is_empty());
    assert_ne!(c.edit_stamp(id)?, edited);
    Ok(())
}
#[test]
fn adding_a_folder_imports_sidecar_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    let edited = folder.join("edited.dng");
    let plain = folder.join("plain.dng");
    std::fs::write(&edited, b"synthetic raw identity")?;
    std::fs::write(&plain, b"another synthetic raw")?;
    let edit = Recipe {
        exposure: 0.75,
        ..Default::default()
    };
    super::legacy_sidecar::save(&edited, &edit, &ExportOptions::default(), dir.path())?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    assert_eq!(cat.add_folder(&folder)?, 2);
    let photos = cat.photos()?;
    let find = |name: &str| photos.iter().find(|p| p.path.ends_with(name)).unwrap();
    let (edited_photo, plain_photo) = (find("edited.dng"), find("plain.dng"));
    assert_eq!(
        cat.load_edit(edited_photo.id, &edited_photo.path)?
            .unwrap()
            .recipe,
        edit
    );
    assert!(cat.load_edit(plain_photo.id, &plain_photo.path)?.is_none());
    // The sidecar is left as it was.
    assert!(super::legacy_sidecar::sidecar_path(&edited).exists());
    Ok(())
}
#[test]
fn virtual_copies_are_created_promoted_renamed_and_removed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("image.ARW"), b"synthetic raw identity")?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let original = cat.photos()?[0].clone();
    let path = original.path.clone();
    cat.set_metadata(original.id, 3, 1, "Red")?;
    let edit = Recipe {
        exposure: 1.25,
        ..Default::default()
    };
    cat.save_edit(
        original.id,
        &path,
        &crate::storage::Identity::read(&path)?,
        &edit,
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    cat.db_for_tests().execute_batch(&format!(
        "INSERT INTO keywords(id,name) VALUES(1,'City');
         INSERT INTO photo_keywords VALUES({},1);",
        original.id
    ))?;
    // A copy of a copy belongs to the same master.
    let first = cat.create_virtual_copy(original.id)?;
    let second = cat.create_virtual_copy(first)?;
    let photos = cat.photos()?;
    assert_eq!(photos.len(), 3);
    let copy = photos.iter().find(|p| p.id == first).unwrap();
    assert_eq!(copy.path, path);
    assert_eq!(copy.master, Some(original.id));
    assert_eq!(copy.copy_name, "Copy 1");
    assert_eq!((copy.rating, copy.flag, copy.label.as_str()), (3, 1, "Red"));
    assert_eq!(copy.keywords, ["City"]);
    let copy = photos.iter().find(|p| p.id == second).unwrap();
    assert_eq!(
        (copy.master, copy.copy_name.as_str()),
        (Some(original.id), "Copy 2")
    );
    assert_eq!(cat.load_edit(first, &path)?.unwrap().recipe, edit);
    // Each copy keeps its own edit.
    let other = Recipe {
        exposure: -0.5,
        ..Default::default()
    };
    cat.save_edit(
        first,
        &path,
        &crate::storage::Identity::read(&path)?,
        &other,
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    assert_eq!(cat.load_edit(original.id, &path)?.unwrap().recipe, edit);
    assert_eq!(cat.load_edit(first, &path)?.unwrap().recipe, other);

    assert!(cat.set_copy_name(original.id, "Nope").is_err());
    cat.set_copy_name(second, "  B&W ")?;
    cat.set_copy_as_master(second)?;
    assert!(cat.set_copy_as_master(second).is_err());
    let photos = cat.photos()?;
    let find = |id| photos.iter().find(|p| p.id == id).unwrap();
    assert_eq!(
        (find(second).master, find(second).copy_name.as_str()),
        (None, "")
    );
    assert_eq!(
        (
            find(original.id).master,
            find(original.id).copy_name.as_str()
        ),
        (Some(second), "B&W")
    );
    assert_eq!(find(first).master, Some(second));
    // The next copy takes the first free number.
    let third = cat.create_virtual_copy(second)?;
    assert_eq!(
        cat.photos()?
            .iter()
            .find(|p| p.id == third)
            .unwrap()
            .copy_name,
        "Copy 2"
    );

    assert!(cat.remove_virtual_copy(second).is_err());
    cat.remove_virtual_copy(first)?;
    let photos = cat.photos()?;
    assert_eq!(photos.len(), 3);
    assert!(photos.iter().all(|p| p.id != first));
    assert!(cat.load_edit(original.id, &path)?.is_some());
    Ok(())
}
#[test]
fn collection_kinds_follow_lightroom_creation_ids() {
    use CollectionKind::*;
    for (id, name, kind) in [
        ("com.adobe.ag.library.group", "Trips", Set),
        ("com.adobe.ag.library.collection", "Japan", Collection),
        (
            "com.adobe.ag.library.collection",
            "quick collection",
            System,
        ),
        ("com.adobe.ag.library.smart_collection", "Five Stars", Smart),
        ("com.adobe.ag.print", "Print", Collection),
        ("com.adobe.ag.print.unsaved", "Unsaved Print", System),
    ] {
        assert_eq!(
            CollectionKind::from_lightroom(id, name),
            kind,
            "{id} {name}"
        );
    }
}
#[test]
fn lightroom_import_copies_photo_info_from_apex_values() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("info.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "ALTER TABLE Adobe_images ADD COLUMN fileWidth;
             ALTER TABLE Adobe_images ADD COLUMN fileHeight;
             UPDATE Adobe_images SET fileWidth=6000, fileHeight=4000;
             UPDATE Adobe_images SET orientation='BC' WHERE id_local=40;
             CREATE TABLE AgHarvestedExifMetadata(image, aperture, shutterSpeed, isoSpeedRating,
                 focalLength, cameraModelRef, lensRef);
             CREATE TABLE AgInternedExifCameraModel(id_local, value);
             CREATE TABLE AgInternedExifLens(id_local, value);
             INSERT INTO AgInternedExifCameraModel VALUES(1,'ILCE-7M2');
             INSERT INTO AgInternedExifLens VALUES(2,'FE 55mm F1.8 ZA');
             INSERT INTO AgHarvestedExifMetadata VALUES(40, 2.0, 4.643856, 1000, 55, 1, 2);",
        )?;
    }
    let output = d.path().join("info.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &output)?;
    let cat = Catalog::open(&output)?;
    let info = cat.photo_info(PhotoId(40))?.unwrap();
    assert_eq!(info.camera.as_deref(), Some("ILCE-7M2"));
    assert_eq!(info.lens.as_deref(), Some("FE 55mm F1.8 ZA"));
    assert_eq!(info.aperture_text().as_deref(), Some("f/2"));
    assert_eq!(info.shutter_text().as_deref(), Some("1/25 sec"));
    assert_eq!(info.exposure_text().as_deref(), Some("1/25 sec at f/2"));
    assert_eq!(info.focal_text().as_deref(), Some("55 mm"));
    assert_eq!(info.iso_text().as_deref(), Some("ISO 1000"));
    // A quarter-turned photo shows taller than it is stored.
    assert_eq!(info.dimensions_text().as_deref(), Some("4000 × 6000"));
    // A virtual copy has its master's info, read one by one or all at once.
    assert_eq!(cat.photo_info(PhotoId(41))?, Some(info.clone()));
    let all = cat.photo_infos()?;
    assert_eq!(all.get(&PhotoId(40)), Some(&info));
    assert_eq!(all.get(&PhotoId(41)), Some(&info));
    Ok(())
}
#[test]
fn photo_info_formats_as_lightroom_shows_it() {
    let info = PhotoInfo {
        aperture: Some(1.7959),
        exposure: Some(2.5),
        focal: Some(23.),
        ..Default::default()
    };
    assert_eq!(info.aperture_text().as_deref(), Some("f/1.8"));
    assert_eq!(info.shutter_text().as_deref(), Some("2.5 sec"));
    assert_eq!(info.focal_text().as_deref(), Some("23 mm"));
    assert_eq!(PhotoInfo::default().exposure_text(), None);
    let slow = |t| PhotoInfo {
        exposure: Some(t),
        ..Default::default()
    };
    assert_eq!(slow(0.8).shutter_text().as_deref(), Some("0.8 sec"));
    assert_eq!(slow(0.5).shutter_text().as_deref(), Some("1/2 sec"));
    assert_eq!(slow(1. / 3.).shutter_text().as_deref(), Some("1/3 sec"));
}
#[test]
fn edit_times_come_from_rawmakase_or_else_lightroom_history() -> Result<()> {
    let d = tempfile::tempdir()?;
    let c = Catalog::create(&d.path().join("c.rawmakase"))?;
    c.db_for_tests().execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO photos(id, folder, filename, original_path) VALUES
             (1, 1, 'a.RAF', 'a.RAF'), (2, 1, 'b.RAF', 'b.RAF'), (3, 1, 'c.RAF', 'c.RAF');
         UPDATE photos SET edited_at = '2024-05-01 12:00:00' WHERE id = 1;
         INSERT INTO lightroom_history(photo, position, created, text) VALUES
             (2, 0, 0, ''), (2, 1, 86400, '');",
    )?;
    let times = c.edit_times()?;
    assert_eq!(
        times.get(&PhotoId(1)).map(String::as_str),
        Some("2024-05-01 12:00:00")
    );
    // Lightroom's latest step, counted from 2001.
    assert_eq!(
        times.get(&PhotoId(2)).map(String::as_str),
        Some("2001-01-02 00:00:00")
    );
    assert!(!times.contains_key(&PhotoId(3)));
    Ok(())
}

/// A develop-history snapshot as Lightroom stores it: a 4-byte big-endian
/// length and a zlib stream.
pub(super) fn compressed(text: &str) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(text.as_bytes()).unwrap();
    let mut blob = (text.len() as u32).to_be_bytes().to_vec();
    blob.extend(z.finish().unwrap());
    blob
}
#[test]
fn imported_develop_history_is_copied_in_date_order_and_decoded() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("history.lrcat");
    fixture(&source)?;
    let db = Connection::open(&source)?;
    // dateCreated deliberately disagrees with id_local throughout, so the copy
    // has to order by date rather than pass the rows on in table order.
    for (image, id, created, name, text) in [
        (
            40,
            1,
            400.,
            "zlib",
            Some(compressed("s = { Exposure2012 = 0.5 }")),
        ),
        (
            40,
            2,
            100.,
            "plain",
            Some(b"s = { Contrast = 25 }".to_vec()),
        ),
        (40, 3, 300., "no text", None),
        (
            41,
            4,
            200.,
            "other photo",
            Some(b"s = { Highlights = 10 }".to_vec()),
        ),
    ] {
        db.execute(
            "INSERT INTO Adobe_libraryImageDevelopHistoryStep VALUES (?,?,?,?,?)",
            rusqlite::params![image, id, created, name, text],
        )?;
    }
    drop(db);

    let dest = d.path().join("history.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &dest)?;
    let cat = Catalog::open(&dest)?;
    let steps = cat.lightroom_history(PhotoId(40))?;
    // Ordered by dateCreated, the step with no text dropped, the zlib snapshot
    // decoded to the develop settings it holds.
    assert_eq!(
        steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["plain", "zlib"]
    );
    assert_eq!(steps[1].text, "s = { Exposure2012 = 0.5 }");
    assert_eq!(
        cat.lightroom_history(PhotoId(41))?[0].text,
        "s = { Highlights = 10 }"
    );
    Ok(())
}
#[test]
fn reopening_a_catalog_adds_the_tables_a_newer_release_needs() -> Result<()> {
    use crate::storage::bitmaps::Bitmap;
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"schema fixture")?;
    let dest = d.path().join("schema.rawmakase");
    let mut cat = Catalog::create(&dest)?;
    cat.add_folder(&photos)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    // An older catalog, missing tables this release writes. Dropping a table
    // takes its rows with it, so what matters below is that the table comes back
    // with the shape the code expects, not that old rows survive.
    {
        let db = Connection::open(&dest)?;
        db.execute_batch(
            "DROP TABLE local_edits; DROP TABLE bitmaps; DROP TABLE lightroom_history;",
        )?;
    }

    // Opening runs the schema again, which is what has to fill them in.
    let mut cat = Catalog::open(&dest)?;
    let present: Vec<String> = cat
        .db_for_tests()
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name IN
         ('local_edits','bitmaps','lightroom_history') ORDER BY name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(present, ["bitmaps", "lightroom_history", "local_edits"]);

    // And they work: a bitmap and an edit both round trip through the new tables.
    let bitmap = Bitmap {
        width: 1,
        height: 1,
        channels: 1,
        depth: 1,
        data: vec![7],
    };
    let hash = cat.put_bitmap(&bitmap)?;
    assert_eq!(cat.bitmap(&hash)?, Some(bitmap));
    cat.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &Recipe::default(),
        &ExportOptions::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    assert!(cat.load_edit(id, &photo)?.is_some());
    Ok(())
}
#[test]
fn lightroom_import_reads_each_photos_descriptive_metadata() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("descriptive.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute(
            "CREATE TABLE Adobe_AdditionalMetadata(id_local INTEGER, image INTEGER, xmp TEXT)",
            [],
        )?;
        let packet = |title: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
                  xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:exif="http://ns.adobe.com/exif/1.0/"
                  exif:DateTimeOriginal="2021-06-06T10:00:00.25+01:00" xmp:Rating="1">
                  <dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title>
                  <dc:creator><rdf:Seq><rdf:li>Example</rdf:li></rdf:Seq></dc:creator>
                </rdf:Description></rdf:RDF></x:xmpmeta>"#
            )
        };
        // Lightroom Classic stores it as it does history: the length, big-endian,
        // then a zlib stream. Plain text is read too.
        let compressed = |text: &str| -> Vec<u8> {
            use std::io::Write;
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(text.as_bytes()).unwrap();
            let mut blob = (text.len() as u32).to_be_bytes().to_vec();
            blob.extend(encoder.finish().unwrap());
            blob
        };
        db.execute(
            "INSERT INTO Adobe_AdditionalMetadata VALUES(1, 40, ?), (2, 41, ?)",
            params![compressed(&packet("Master")), packet("Copy")],
        )?;
    }
    let destination = d.path().join("descriptive.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let title = |id| -> Result<_> { Ok(cat.descriptive(id)?.title) };
    assert_eq!(
        title(PhotoId(40))?,
        Some(Value::Set(LangAlt::new("Master")))
    );
    assert_eq!(title(PhotoId(41))?, Some(Value::Set(LangAlt::new("Copy"))));
    let master = cat.descriptive(PhotoId(40))?;
    assert_eq!(master.creator, Some(Value::Set(vec!["Example".into()])));
    assert_eq!(master.capture.unwrap().offset.as_deref(), Some("+01:00"));
    // Rating stays Lightroom's own column's.
    let photos = cat.photos()?;
    assert_eq!(
        photos.iter().find(|p| p.id == PhotoId(40)).unwrap().rating,
        4
    );
    Ok(())
}
/// An XMP packet holding only `property`.
fn lightroom_packet(property: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:exif="http://ns.adobe.com/exif/1.0/">
          {property}
        </rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}
/// A catalog from before Lightroom's caption table had both columns still imports.
#[test]
fn lightroom_import_reads_a_caption_table_without_copyright() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("old.lrcat");
    fixture(&source)?;
    Connection::open(&source)?.execute_batch(
        "CREATE TABLE AgLibraryIPTC(id_local INTEGER, image INTEGER, caption);
         INSERT INTO AgLibraryIPTC VALUES(1, 40, 'Table');",
    )?;
    let destination = d.path().join("old.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let read = Catalog::open(&destination)?.descriptive(PhotoId(40))?;
    assert_eq!(read.caption, Some(Value::Set(LangAlt::new("Table"))));
    assert_eq!(read.copyright, None);
    Ok(())
}
/// More captions than one read takes, and one too large to be a caption.
#[test]
fn lightroom_import_reads_captions_in_bounded_batches() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("batches.lrcat");
    fixture(&source)?;
    Connection::open(&source)?.execute_batch(
        "CREATE TABLE AgLibraryIPTC(id_local INTEGER, image INTEGER, caption, copyright);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40)
         INSERT INTO AgLibraryIPTC SELECT i, 41, 'Copy', NULL FROM n;
         INSERT INTO AgLibraryIPTC VALUES
             (41, 40, 'After the first batches', NULL),
             (42, 42, printf('%.*c', 1048577, 'x'), 'Example');
         INSERT INTO Adobe_images(id_local,rootFile,masterImage) VALUES (42,30,40);",
    )?;
    let destination = d.path().join("batches.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let set = |text| Some(Value::Set(LangAlt::new(text)));
    assert_eq!(
        cat.descriptive(PhotoId(40))?.caption,
        set("After the first batches")
    );
    assert_eq!(cat.descriptive(PhotoId(41))?.caption, set("Copy"));
    let oversized = cat.descriptive(PhotoId(42))?;
    assert_eq!(oversized.caption, None);
    assert_eq!(oversized.copyright, set("Example"));
    Ok(())
}
/// Lightroom's own table says when a photo was taken, in the catalog and on
/// export; its XMP adds to that only when both say the same second, or the
/// table says nothing.
#[test]
fn lightroom_import_keeps_the_capture_time_of_lightrooms_table() -> Result<()> {
    let import_xmp = |table: &str, xmp: &str| -> Result<(Option<String>, String)> {
        let d = tempfile::tempdir()?;
        let source = d.path().join("capture.lrcat");
        fixture(&source)?;
        {
            let db = Connection::open(&source)?;
            db.execute_batch(
                "CREATE TABLE Adobe_AdditionalMetadata(id_local INTEGER, image INTEGER, xmp TEXT);",
            )?;
            db.execute(
                "UPDATE Adobe_images SET captureTime=? WHERE id_local=40",
                params![table],
            )?;
            db.execute(
                "INSERT INTO Adobe_AdditionalMetadata VALUES(1, 40, ?)",
                params![lightroom_packet(&format!(
                    "<exif:DateTimeOriginal>{xmp}</exif:DateTimeOriginal>"
                ))],
            )?;
        }
        let destination = d.path().join("capture.rawmakase");
        import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
        let capture = Catalog::open(&destination)?
            .descriptive(PhotoId(40))?
            .capture;
        let captured: String = Connection::open(&destination)?.query_row(
            "SELECT captured FROM photos WHERE id=40",
            [],
            |r| r.get(0),
        )?;
        // What an export writes says the same as the catalog.
        let capture = capture.expect("a capture time of the catalog's own");
        assert!(
            captured.starts_with(&capture.captured),
            "{capture:?} {captured}"
        );
        Ok((capture.offset, captured))
    };
    let import = |table: &str| import_xmp(table, "2024-05-01T12:30:00.25+02:00");
    let offset = || Some("+02:00".to_string());
    let xmp = || "2024-05-01T12:30:00.250".to_string();
    assert_eq!(import("2024-05-01T12:30:00.25")?, (offset(), xmp()));
    assert_eq!(import("2024-05-01T12:30")?, (offset(), xmp()));
    // A time without seconds is on the minute, not anywhere within it.
    assert_eq!(
        import_xmp("2024-05-01T12:30", "2024-05-01T12:30:45+02:00")?,
        (None, "2024-05-01T12:30:00.000".to_string())
    );
    assert_eq!(import("")?, (offset(), xmp()));
    // The table's subseconds stay where the XMP has none.
    assert_eq!(
        import_xmp("2024-05-01T12:30:00.5", "2024-05-01T12:30:00+02:00")?,
        (offset(), "2024-05-01T12:30:00.500".to_string())
    );
    assert_eq!(
        import("2023-05-01T12:30:00")?,
        (None, "2023-05-01T12:30:00.000".to_string())
    );
    Ok(())
}
/// Lightroom gives a file with no capture date its modification time. That sorts
/// the photo, but an export must not write it as the date it was taken.
#[test]
fn lightroom_import_leaves_a_photo_without_a_capture_date_undated() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("undated.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "CREATE TABLE Adobe_AdditionalMetadata(id_local INTEGER, image INTEGER, xmp TEXT);",
        )?;
        db.execute(
            "INSERT INTO Adobe_AdditionalMetadata VALUES(1, 40, ?)",
            params![lightroom_packet(
                r#"<dc:description><rdf:Alt><rdf:li xml:lang="x-default">XMP</rdf:li></rdf:Alt></dc:description>"#
            )],
        )?;
    }
    let destination = d.path().join("undated.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let read = Catalog::open(&destination)?.descriptive(PhotoId(40))?;
    assert_eq!(read.caption, Some(Value::Set(LangAlt::new("XMP"))));
    assert_eq!(read.capture, None);
    let captured: String = Connection::open(&destination)?.query_row(
        "SELECT captured FROM photos WHERE id=40",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(captured, "2021-06-06T10:00:00");
    Ok(())
}
/// Lightroom's caption table fills what the photo's XMP lacks, and only that.
#[test]
fn lightroom_import_takes_captions_its_xmp_lacks_from_the_iptc_table() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("iptc.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "CREATE TABLE Adobe_AdditionalMetadata(id_local INTEGER, image INTEGER, xmp TEXT);
             CREATE TABLE AgLibraryIPTC(id_local INTEGER, image INTEGER, caption, copyright);
             INSERT INTO AgLibraryIPTC VALUES(1, 40, 'Table', 'Example'), (2, 41, 'Copy', ' ');",
        )?;
        db.execute(
            "INSERT INTO Adobe_AdditionalMetadata VALUES(1, 40, ?)",
            params![lightroom_packet(
                r#"<dc:description><rdf:Alt><rdf:li xml:lang="x-default">XMP</rdf:li></rdf:Alt></dc:description>"#
            )],
        )?;
    }
    let destination = d.path().join("iptc.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let set = |text| Some(Value::Set(LangAlt::new(text)));
    let master = cat.descriptive(PhotoId(40))?;
    assert_eq!(master.caption, set("XMP"));
    assert_eq!(master.copyright, set("Example"));
    let copy = cat.descriptive(PhotoId(41))?;
    assert_eq!(copy.caption, set("Copy"));
    assert_eq!(copy.copyright, None);
    Ok(())
}
#[test]
fn lightroom_keyword_export_options_are_imported() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("keywords.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "ALTER TABLE AgLibraryKeyword ADD COLUMN includeOnExport INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE AgLibraryKeyword ADD COLUMN includeParents INTEGER NOT NULL DEFAULT 1;
             UPDATE AgLibraryKeyword SET includeOnExport=0 WHERE id_local=60;
             INSERT INTO AgLibraryKeyword VALUES(61,'Old Town',60,1,1),(62,'Square',61,1,0);
             INSERT INTO AgLibraryKeywordImage VALUES(40,62);",
        )?;
    }
    let destination = d.path().join("keywords.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let exported = |cat: &Catalog| -> Result<Vec<(Vec<String>, Vec<bool>)>> {
        Ok(cat
            .keywords(PhotoId(40))?
            .into_iter()
            .map(|k| (k.path, k.exported))
            .collect())
    };
    let expected = vec![
        (vec!["City".to_string()], vec![false]),
        (
            vec!["City".to_string(), "Old Town".into(), "Square".into()],
            vec![false, false, true],
        ),
    ];
    assert_eq!(exported(&cat)?, expected);
    Ok(())
}
#[test]
fn lightroom_root_keyword_is_left_out_and_holds_the_top_level() -> Result<()> {
    // Lightroom's hidden root (59, no name, no parent) is imported as a
    // nameless keyword; "City" is under it, as in every real catalog.
    let d = tempfile::tempdir()?;
    let source = d.path().join("root.lrcat");
    fixture(&source)?;
    let destination = d.path().join("root.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let mut cat = Catalog::open(&destination)?;
    let paths = |cat: &Catalog, id| -> Result<Vec<(Vec<String>, Vec<bool>)>> {
        Ok(cat
            .keywords(id)?
            .into_iter()
            .map(|k| (k.path, k.exported))
            .collect())
    };
    assert_eq!(
        paths(&cat, PhotoId(40))?,
        [(vec!["City".to_string()], vec![true])]
    );
    // A typed name finds the imported keyword, at the top and below it.
    assert_eq!(cat.keyword_at(&["City".into()])?, 60);
    cat.add_keywords(&[PhotoId(41)], &[vec!["City".into(), "Old Town".into()]])?;
    assert_eq!(
        paths(&cat, PhotoId(41))?,
        [(
            vec!["City".to_string(), "Old Town".into()],
            vec![true, true]
        )]
    );
    // A new top-level keyword goes under the root, as Lightroom's do.
    let zebra = cat.keyword_at(&["Zebra".into()])?;
    let parent: Option<i64> =
        cat.db_for_tests()
            .query_row("SELECT parent FROM keywords WHERE id=?", [zebra], |r| {
                r.get(0)
            })?;
    assert_eq!(parent, Some(59));
    // A duplicate an earlier release made beside the root loses to
    // Lightroom's own, the older one.
    cat.db_for_tests()
        .execute_batch("INSERT INTO keywords(id, name, parent) VALUES (900, 'City', NULL);")?;
    assert_eq!(cat.keyword_at(&["City".into()])?, 60);
    cat.add_keyword(&[PhotoId(40)], 900)?;
    assert_eq!(
        paths(&cat, PhotoId(40))?,
        [
            (vec!["City".to_string()], vec![true]),
            (vec!["City".to_string()], vec![true])
        ]
    );
    // The root is never a photo's keyword, nor a name in the Library's list.
    cat.add_keyword(&[PhotoId(40)], 59)?;
    assert_eq!(paths(&cat, PhotoId(40))?.len(), 2);
    let photo = cat.photos()?.into_iter().find(|p| p.id == PhotoId(40));
    assert_eq!(
        photo.map(|p| p.keywords),
        Some(vec!["City".to_string(), "City".into()])
    );
    Ok(())
}
#[test]
fn develop_history_saves_with_the_edit_and_goes_with_the_photo() -> Result<()> {
    use crate::catalog::{HistoryUpdate, SavedHistory, SavedStep, StoredHistory};
    use crate::export_settings::ExportOptions;
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("a.RAF");
    std::fs::write(&photo, b"history fixture")?;
    let mut c = Catalog::create(&d.path().join("history.rawmakase"))?;
    c.add_folder(&photos)?;
    let id = c.photos()?[0].id;
    let edited = Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    let history = SavedHistory {
        origin: Recipe::default(),
        steps: vec![SavedStep {
            name: "Exposure".into(),
            value: "+0.50".into(),
            recipe: edited.clone(),
        }],
        applied: 1,
    };
    let export = ExportOptions::default();
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &edited,
        &export,
        HistoryUpdate::Replace(&history),
    )?;
    assert_eq!(
        c.load_history(id).readable().unwrap(),
        Some(history.clone())
    );
    // Saving from outside Develop keeps it.
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &Recipe::default(),
        &export,
        HistoryUpdate::Keep,
    )?;
    assert_eq!(
        c.load_history(id).readable().unwrap(),
        Some(history.clone())
    );
    // A History from a newer release is left unread, not misread.
    c.db_for_tests().execute(
        "UPDATE develop_history SET data=? WHERE photo=?",
        rusqlite::params![
            {
                use std::io::Write;
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
                z.write_all(br#"{"version": 99}"#)?;
                z.finish()?
            },
            id.0
        ],
    )?;
    assert_eq!(c.load_history(id), StoredHistory::Newer);
    // A damaged one is reported as unreadable, with why, not as a newer release's.
    let stored = |c: &Catalog| -> Result<Vec<u8>> {
        Ok(c.db_for_tests().query_row(
            "SELECT data FROM develop_history WHERE photo=?",
            [id.0],
            |r| r.get(0),
        )?)
    };
    let later = stored(&c)?;
    for damaged in [b"not zlib".to_vec(), {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        z.write_all(br#"{"version": 1, "pool": []}"#)?;
        z.finish()?
    }] {
        c.db_for_tests().execute(
            "UPDATE develop_history SET data=? WHERE photo=?",
            rusqlite::params![damaged, id.0],
        )?;
        let StoredHistory::Unreadable(why) = c.load_history(id) else {
            panic!("a damaged History read as {:?}", c.load_history(id));
        };
        assert!(!why.is_empty());
    }
    c.db_for_tests().execute(
        "UPDATE develop_history SET data=? WHERE photo=?",
        rusqlite::params![later, id.0],
    )?;
    // Saving that keeps it (an export-only change) keeps that History.
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &edited,
        &export,
        HistoryUpdate::Keep,
    )?;
    let count = |c: &Catalog| -> Result<i64> {
        Ok(c.db_for_tests()
            .query_row("SELECT COUNT(*) FROM develop_history", [], |r| r.get(0))?)
    };
    assert_eq!(count(&c)?, 1);
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &edited,
        &export,
        HistoryUpdate::Replace(&history),
    )?;
    // Replacing it with an empty one stores none, as a cleared History is.
    let empty = SavedHistory {
        origin: edited.clone(),
        steps: Vec::new(),
        applied: 0,
    };
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &edited,
        &export,
        HistoryUpdate::Replace(&empty),
    )?;
    assert_eq!(c.load_history(id), StoredHistory::None);
    assert_eq!(count(&c)?, 0);
    c.save_edit(
        id,
        &photo,
        &crate::storage::Identity::read(&photo)?,
        &edited,
        &export,
        HistoryUpdate::Replace(&history),
    )?;
    // A virtual copy starts with the History of the edit it copies, and takes its
    // own with it when removed.
    let copy = c.create_virtual_copy(id)?;
    assert_eq!(c.load_history(copy).readable().unwrap(), Some(history));
    assert_eq!(count(&c)?, 2);
    c.remove_virtual_copy(copy)?;
    assert_eq!(count(&c)?, 1);
    // Removing the photo removes its History.
    c.db_for_tests()
        .execute("DELETE FROM photos WHERE id=?", [id.0])?;
    assert_eq!(count(&c)?, 0);
    // A catalog that can't be read just then says so, as a History not read.
    c.db_for_tests().execute("DROP TABLE develop_history", [])?;
    assert!(matches!(c.load_history(id), StoredHistory::Unreadable(_)));
    Ok(())
}
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn develop_history_stores_each_large_setting_once() -> Result<()> {
    use crate::catalog::{SavedHistory, SavedStep};
    let m = crate::camera_data::Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2.0198677, 1., 1.8874172],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let base = Recipe {
        profile: crate::camera_profiles::open::color(&m).map(std::sync::Arc::new),
        ..Default::default()
    };
    assert!(base.profile.is_some());
    let one = serde_json::to_string(&base)?.len();
    let steps = (1..=100)
        .map(|i| SavedStep {
            name: "Exposure".into(),
            value: String::new(),
            recipe: Recipe {
                exposure: i as f32 / 100.,
                ..base.clone()
            },
        })
        .collect();
    let history = SavedHistory {
        origin: base,
        steps,
        applied: 100,
    };
    let mut storer = crate::model::stored_recipe::Storer::new();
    let encoded = super::develop_history::encode(&history, &mut storer)?;
    let assets = crate::storage::recipe_assets::InMemory::of(storer.assets());
    // A hundred steps cost less than two recipes would uncompressed.
    assert!(
        encoded.len() < 2 * one,
        "{} bytes for a {one}-byte recipe",
        encoded.len()
    );
    assert_eq!(
        super::develop_history::decode(&encoded, &assets)?,
        Some(history)
    );
    Ok(())
}
#[test]
fn profile_corrections_without_the_adobe_profile_use_the_built_in_correction_and_say_so()
-> Result<()> {
    let m = crate::camera_data::Metadata {
        lens_model: "FE 55mm F1.8 ZA".into(),
        lens: Some(crate::optics::LensCorrection {
            source: "Sony built-in".into(),
            default_on: false,
            vignetting: None,
            distortion: None,
            chromatic: None,
            gain_map: None,
            ..Default::default()
        }),
        ..Default::default()
    };
    let (r, w) = convert_develop("s = { LensProfileEnable = 1 }", &m, &[], None)?;
    assert!(r.lens_profile && r.lens_builtin);
    assert!(
        w.iter()
            .any(|s| s.contains("FE 55mm F1.8 ZA") && s.contains("using Sony built-in")),
        "{w:?}"
    );
    // Off leaves Sony's opt-in data off, with nothing to report.
    let (r, w) = convert_develop("s = { LensProfileEnable = 0 }", &m, &[], None)?;
    assert!(!r.lens_profile && !r.lens_builtin);
    assert!(w.is_empty(), "{w:?}");
    // Without any correction to fall back on, it says that too.
    let bare = crate::camera_data::Metadata {
        lens_model: "FE 55mm F1.8 ZA".into(),
        ..Default::default()
    };
    let (_, w) = convert_develop("s = { LensProfileEnable = 1 }", &bare, &[], None)?;
    assert!(w.iter().any(|s| s.contains("no lens correction")), "{w:?}");
    // With Lightroom's Lens Corrections panel switched off, nothing renders and
    // nothing is reported missing.
    let (r, w) = convert_develop(
        "s = { LensProfileEnable = 1, EnableLensCorrections = false }",
        &m,
        &[],
        None,
    )?;
    assert!(w.is_empty(), "{w:?}");
    assert!(!r.resolved(&m).lens_builtin);
    // As the preview and renderer see it: bypassed first, then resolved.
    assert!(!r.as_rendered().resolved(&m).lens_builtin);
    Ok(())
}
#[test]
fn snapshots_are_named_states_kept_per_photo_and_listed_alphabetically() -> Result<()> {
    use crate::catalog::SnapshotSettings;
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"snapshot fixture")?;
    let mut c = Catalog::create(&d.path().join("snapshots.rawmakase"))?;
    c.add_folder(&photos)?;
    let id = c.photos()?[0].id;
    let warm = Recipe {
        temperature: 7000.,
        ..Default::default()
    };
    let b = c.add_snapshot(
        id,
        "  bright ",
        &Recipe {
            exposure: 1.,
            ..Default::default()
        },
    )?;
    let a = c.add_snapshot(id, "Warm", &warm)?;
    assert!(c.add_snapshot(id, "  ", &warm).is_err());
    let names: Vec<_> = c.snapshots(id)?.into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["bright", "Warm"]);
    c.rename_snapshot(b, "Bright")?;
    c.update_snapshot(a, &Recipe::default())?;
    let snapshots = c.snapshots(id)?;
    assert_eq!(snapshots[0].name, "Bright");
    assert_eq!(
        snapshots[1].settings,
        SnapshotSettings::Recipe(Box::default())
    );
    c.delete_snapshot(b)?;
    assert_eq!(c.snapshots(id)?.len(), 1);
    // A virtual copy has its own; removing a photo removes its snapshots.
    let copy = c.create_virtual_copy(id)?;
    assert!(c.snapshots(copy)?.is_empty());
    c.add_snapshot(copy, "Copy look", &warm)?;
    c.remove_virtual_copy(copy)?;
    let left: i64 =
        c.db_for_tests()
            .query_row("SELECT COUNT(*) FROM develop_snapshots", [], |r| r.get(0))?;
    assert_eq!(left, 1);
    Ok(())
}
#[test]
fn lightroom_snapshots_import_with_their_photo() -> Result<()> {
    use crate::catalog::SnapshotSettings;
    let d = tempfile::tempdir()?;
    let source = d.path().join("snapshots.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "CREATE TABLE Adobe_libraryImageDevelopSnapshot(id_local INTEGER, image INTEGER, name TEXT, text BLOB);
             INSERT INTO Adobe_libraryImageDevelopSnapshot VALUES
                (1, 40, 'Before crop', 's = { Exposure2012 = 0.5 }'),
                (2, 99, 'Other catalog photo', 's = { Exposure2012 = 1 }');",
        )?;
    }
    let destination = d.path().join("snapshots.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let snapshots = cat.snapshots(PhotoId(40))?;
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].name, "Before crop");
    assert_eq!(
        snapshots[0].settings,
        SnapshotSettings::Lightroom("s = { Exposure2012 = 0.5 }".into())
    );
    Ok(())
}
#[test]
fn lightroom_15_controls_at_rest_are_not_reported() -> Result<()> {
    // Lightroom 15 writes these into every Develop record. Glow's own controls do
    // nothing while Glow is 0, and the SDR and HDR values only apply in HDR editing.
    let text = r#"s = { Exposure2012 = 0.5, Glow = 0, GlowRange = 50, GlowSpread = 50, GlowStyle = 0, GlowWarmth = 0, HDREditMode = 0, HDRMaxValue = 2.3, SDRBlend = 0, SDRBrightness = 0, SDRClarity = 0, SDRContrast = 0, SDRHighlights = 0, SDRShadows = 0, SDRWhites = 0, EnableDistractionRemoval = true }"#;
    let (r, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.exposure, 0.5);
    // An active Glow is still reported.
    let text = "s = { Glow = 20, GlowRange = 50, HDRMaxValue = 2.3 }";
    let (_, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(!w.is_empty());
    // HDR on is kept, never dropped: rendered without it, the edit would be SDR. With
    // an adjustment HDR does not render yet, its HDR master is what is refused.
    let text = "s = { Exposure2012 = 0.5, HDREditMode = 1, HDRMaxValue = 5 }";
    let (r, _) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(r.hdr.is_active());
    assert_eq!(r.hdr.limit, 5.);
    assert!(crate::model::hdr::check_recipe(&r).is_ok());
    let text = "s = { Exposure2012 = 0.5, Clarity2012 = 60, HDREditMode = 1, HDRMaxValue = 5 }";
    let (r, _) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(r.hdr.is_active());
    let error = crate::model::hdr::check_recipe(&r).unwrap_err().to_string();
    assert!(error.contains("HDR"), "{error}");
    // HDR values set while HDR is off are kept, so switching it on restores them.
    let text = "s = { Exposure2012 = 0.5, HDREditMode = 0, HDRMaxValue = 3.5, SDRBrightness = 20, SDRBlend = -40 }";
    let (r, w) = convert_develop(text, &crate::camera_data::Metadata::default(), &[], None)?;
    assert!(w.is_empty(), "{w:?}");
    assert!(!r.hdr.enabled);
    assert_eq!(r.hdr.limit, 3.5);
    assert_eq!(
        (r.hdr.sdr.brightness, r.hdr.sdr.blend),
        (20. * 0.01, -40. * 0.01)
    );
    Ok(())
}
#[test]
fn raw_cameras_leave_out_cameras_seen_only_in_jpegs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.ARW", "b.JPG", "c.jpg"] {
        std::fs::write(folder.join(name), name)?;
    }
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let info = |camera: &str| {
        Some(PhotoInfo {
            camera: Some(camera.into()),
            ..Default::default()
        })
    };
    let infos: Vec<_> = cat
        .photos()?
        .iter()
        .map(|p| match p.filename.as_str() {
            "a.ARW" => (p.id, info("ILCE-7M2")),
            "b.JPG" => (p.id, info("ILCE-7M2")),
            _ => (p.id, info("iPhone 8")),
        })
        .collect();
    cat.fill_photo_info(&infos)?;
    assert_eq!(cat.cameras()?, ["ILCE-7M2", "iPhone 8"]);
    assert_eq!(cat.raw_cameras()?, ["ILCE-7M2"]);
    Ok(())
}

#[test]
fn raw_paths_for_camera_filters_jpegs_before_capping_and_includes_alias_fallback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    // More than 32 JPEGs for the same camera before its RAW master, plus
    // RAWs from two other bodies (one with multiple files, to verify 1-per-body fallback).
    for i in 0..40 {
        std::fs::write(folder.join(format!("img_{i:02}.JPG")), "jpg")?;
    }
    std::fs::write(folder.join("z_raw.ARW"), "raw")?;
    std::fs::write(folder.join("other_1.CR3"), "cr3")?;
    std::fs::write(folder.join("other_2.CR3"), "cr3")?;
    std::fs::write(folder.join("third.NEF"), "nef")?;

    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let info = |camera: &str| {
        Some(PhotoInfo {
            camera: Some(camera.into()),
            ..Default::default()
        })
    };
    let mut raw_id = None;
    let infos: Vec<_> = cat
        .photos()?
        .iter()
        .map(|p| {
            let cam = match p.filename.as_str() {
                "z_raw.ARW" => {
                    raw_id = Some(p.id);
                    "Sony ILCE-7M4"
                }
                "other_1.CR3" | "other_2.CR3" => "Canon EOS Rebel T8i",
                "third.NEF" => "NIKON Z f",
                _ => "Sony ILCE-7M4",
            };
            (p.id, info(cam))
        })
        .collect();
    cat.fill_photo_info(&infos)?;
    // Add a virtual copy of the RAW master; copies must not be duplicated in the list.
    cat.create_virtual_copy(raw_id.unwrap())?;

    let resolved_folder = cat.folders()?[0].path.clone();
    let paths = cat.raw_paths_for_camera("ILCE-7M4")?;
    assert!(paths.iter().all(|p| p.is_file()), "got {paths:?}");
    assert_eq!(paths[0], resolved_folder.join("z_raw.ARW"));
    // Matched RAW first, then 1 per distinct remaining RAW camera (2 other bodies).
    assert_eq!(paths.len(), 3, "got {paths:?}");
    assert!(paths.iter().all(|p| p.extension() != Some("JPG".as_ref())));
    assert!(paths.contains(&resolved_folder.join("other_1.CR3")));
    assert!(!paths.contains(&resolved_folder.join("other_2.CR3")));
    assert!(paths.contains(&resolved_folder.join("third.NEF")));
    assert!(cat.raw_paths_for_camera("   ")?.is_empty());
    Ok(())
}

#[test]
fn removing_folders_leaves_their_files_and_no_rows_behind() -> Result<()> {
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir_all(photos.join("trip/day2"))?;
    for file in ["a.ARW", "trip/b.ARW", "trip/day2/c.ARW"] {
        std::fs::write(photos.join(file), format!("synthetic {file}"))?;
    }
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&photos)?;
    let id = |cat: &Catalog, name: &str| -> Result<PhotoId> {
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.filename == name && p.master.is_none())
            .context("photo")?
            .id)
    };
    let b = id(&cat, "b.ARW")?;
    let copy = cat.create_virtual_copy(b)?;
    cat.add_keywords(&[b, copy], &[vec!["City".to_string()]])?;
    let folder = |cat: &Catalog, relative: &str| -> Result<FolderId> {
        Ok(cat
            .folders()?
            .into_iter()
            .find(|f| f.relative.trim_end_matches('/') == relative)
            .context("folder")?
            .id)
    };
    let trip = [folder(&cat, "trip")?, folder(&cat, "trip/day2")?];

    let removed = cat.remove_folders(&trip)?;
    assert!(removed.contains(&b) && removed.contains(&copy));
    assert_eq!(removed.len(), 3, "b, its copy and c");
    let left: Vec<String> = cat.photos()?.into_iter().map(|p| p.filename).collect();
    assert_eq!(left, ["a.ARW"]);
    assert_eq!(cat.folders()?.len(), 1);
    assert_eq!(cat.roots()?.len(), 1, "the root still has a folder");
    for file in ["a.ARW", "trip/b.ARW", "trip/day2/c.ARW"] {
        assert!(photos.join(file).is_file(), "{file} stays on disk");
    }
    // No row anywhere still names a removed photo.
    let db = cat.db_for_tests();
    let tables: Vec<String> = db
        .prepare("SELECT m.name FROM sqlite_master m, pragma_table_info(m.name) c WHERE m.type='table' AND c.name='photo'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert!(tables.contains(&"photo_keywords".to_string()));
    for table in &tables {
        let orphans: i64 = db.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE photo NOT IN (SELECT id FROM photos)"),
            [],
            |r| r.get(0),
        )?;
        assert_eq!(orphans, 0, "{table} keeps a removed photo");
    }

    // The root's last folder takes the root with it.
    let rest: Vec<FolderId> = cat.folders()?.into_iter().map(|f| f.id).collect();
    assert_eq!(cat.remove_folders(&rest)?.len(), 1);
    assert!(cat.photos()?.is_empty());
    assert!(cat.roots()?.is_empty());
    // And the folder can be added again.
    assert_eq!(cat.add_folder(&photos)?, 3);
    Ok(())
}

#[test]
fn an_imported_catalog_names_the_lightroom_catalog_it_came_from() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("Lightroom Catalog.lrcat");
    fixture(&source)?;
    let imported = import_lightroom(
        &crate::catalog::Opener::for_tests(),
        &source,
        &dir.path().join("Imported.rawmakase"),
    )?;
    assert_eq!(Catalog::open(&imported)?.lightroom_sources()?, [source]);
    let made = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    assert!(made.lightroom_sources()?.is_empty());
    Ok(())
}

#[test]
fn a_removed_folder_forgets_where_it_was_located() -> Result<()> {
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir_all(photos.join("trip"))?;
    std::fs::write(photos.join("a.ARW"), "a")?;
    std::fs::write(photos.join("trip/b.ARW"), "b")?;
    let elsewhere = dir.path().join("external/trip");
    std::fs::create_dir_all(&elsewhere)?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&photos)?;
    let trip = cat
        .folders()?
        .into_iter()
        .find(|f| f.relative.trim_end_matches('/') == "trip")
        .context("trip")?
        .id;
    // Located elsewhere on this computer, then removed; its root stays.
    cat.relink_folder(trip, &elsewhere)?;
    cat.remove_folders(&[trip])?;
    assert_eq!(cat.roots()?.len(), 1);
    // Added again where it is: not refused as being elsewhere.
    let added = cat.import_folder(&photos.join("trip"), &Default::default(), &[])?;
    assert!(added.conflicts.is_empty(), "{:?}", added.conflicts);
    assert_eq!(added.added, 1);
    Ok(())
}

/// A Lightroom import brings no faces: not the regions in the XMP Lightroom keeps for a
/// photo, which a scan would otherwise take for names.
#[test]
fn a_lightroom_import_brings_no_faces() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("faces.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "CREATE TABLE Adobe_AdditionalMetadata(id_local INTEGER, image INTEGER, xmp TEXT);",
        )?;
        db.execute(
            "INSERT INTO Adobe_AdditionalMetadata VALUES(1, 40, ?)",
            params![r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#" xmlns:dc="http://purl.org/dc/elements/1.1/">
 <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Picnic</rdf:li></rdf:Alt></dc:title>
 <mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag>
 <rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.35" stArea:w="0.2" stArea:h="0.3" stArea:unit="normalized"/><mwg-rs:Name>Ann</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li>
 </rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>
</rdf:Description></rdf:RDF></x:xmpmeta>"#],
        )?;
    }
    let destination = d.path().join("faces.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &destination)?;
    let cat = Catalog::open(&destination)?;
    let faces: i64 = cat
        .db_for_tests()
        .query_row("SELECT count(*) FROM faces", [], |r| r.get(0))?;
    assert_eq!(faces, 0);
    // The packet was read: its title came, so the region was left out, not missed.
    assert_eq!(
        cat.descriptive(PhotoId(40))?.title,
        Some(Value::Set(LangAlt::new("Picnic")))
    );
    Ok(())
}

#[test]
fn lightroom_import_preserves_sidecar_extensions_virtual_copies_and_promotion() -> Result<()> {
    let d = tempfile::tempdir()?;
    // 1. Missing sidecarExtensions column imports cleanly with empty sidecars.
    let no_col = d.path().join("no-col.lrcat");
    fixture(&no_col)?;
    let out_no_col = d.path().join("no-col.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &no_col, &out_no_col)?;
    let cat_no_col = Catalog::open(&out_no_col)?;
    assert!(cat_no_col.photos_of(&[PhotoId(40)])?[0].sidecars.is_empty());

    // 2. Populated sidecarExtensions: preserves casing, keeps JPG/THM/WAV/mp3,
    // strips xmp/HEIC/invalid, skips extensions colliding with an independent
    // Adobe_images photo in the same folder, and inherits onto virtual copies.
    let source = d.path().join("sidecars.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "ALTER TABLE AgLibraryFile ADD COLUMN sidecarExtensions;
             UPDATE AgLibraryFile
                SET sidecarExtensions = 'JPG,xmp,WAV,mp3,THM,jpg,HEIC,../evil,JPE'
              WHERE id_local = 30;
             INSERT INTO AgLibraryFile(id_local, folder, idx_filename, baseName, extension)
                VALUES (32, 20, 'image.jpe', 'image', 'jpe');
             INSERT INTO Adobe_images(id_local, rootFile, masterImage)
                VALUES (42, 32, NULL);",
        )?;
    }
    let out = d.path().join("sidecars.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &out)?;
    let mut cat = Catalog::open(&out)?;

    let master = &cat.photos_of(&[PhotoId(40)])?[0];
    assert_eq!(master.sidecars, ["JPG", "mp3", "THM", "WAV"]);
    assert!(master.has_jpeg_sidecar());
    assert_eq!(master.display_name(), format!("{}+JPEG", master.filename));

    // Virtual copy inherits master sidecars via COALESCE(p.master_id, p.id).
    let vc = &cat.photos_of(&[PhotoId(41)])?[0];
    assert_eq!(vc.master, Some(PhotoId(40)));
    assert_eq!(vc.sidecars, ["JPG", "mp3", "THM", "WAV"]);
    assert!(vc.has_jpeg_sidecar());

    // Promoting the virtual copy transfers photo_sidecars to the new master,
    // and removing the demoted copy leaves the new master's sidecars intact.
    cat.set_copy_as_master(PhotoId(41))?;
    assert_eq!(
        cat.photos_of(&[PhotoId(41)])?[0].sidecars,
        ["JPG", "mp3", "THM", "WAV"]
    );
    cat.remove_virtual_copy(PhotoId(40))?;
    assert_eq!(
        cat.photos_of(&[PhotoId(41)])?[0].sidecars,
        ["JPG", "mp3", "THM", "WAV"]
    );
    Ok(())
}

#[test]
fn lightroom_import_prevents_duplicate_sidecar_ownership_across_masters() -> Result<()> {
    let d = tempfile::tempdir()?;
    let source = d.path().join("dup-sidecars.lrcat");
    fixture(&source)?;
    {
        let db = Connection::open(&source)?;
        db.execute_batch(
            "ALTER TABLE AgLibraryFile ADD COLUMN sidecarExtensions;
             UPDATE AgLibraryFile SET sidecarExtensions = 'JPG,WAV' WHERE id_local = 30;
             INSERT INTO AgLibraryFile(id_local, folder, idx_filename, baseName, extension, sidecarExtensions)
                VALUES (33, 20, 'image.DNG', 'image', 'DNG', 'jpg,WAV,THM');
             INSERT INTO Adobe_images(id_local, rootFile, masterImage)
                VALUES (43, 33, NULL);",
        )?;
    }
    let out = d.path().join("dup-sidecars.rawmakase");
    import_lightroom(&crate::catalog::Opener::for_tests(), &source, &out)?;
    let cat = Catalog::open(&out)?;
    assert_eq!(cat.photos_of(&[PhotoId(40)])?[0].sidecars, ["JPG", "WAV"]);
    assert_eq!(
        cat.photos_of(&[PhotoId(43)])?[0].sidecars,
        ["THM"],
        "second same-stem master gets only unclaimed THM, never duplicate JPG/WAV"
    );
    Ok(())
}
