use super::*;
use crate::catalog::ExportScope;
use crate::catalog::folder_sync::digest;
use crate::metadata::{Capture, LangAlt, TextField, Value};

fn test_catalog() -> Result<(tempfile::TempDir, PathBuf, Catalog)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let photos = root.join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"synthetic raw a")?;
    std::fs::write(photos.join("b.JPG"), b"synthetic jpg b")?;
    let mut cat = Catalog::create(&root.join("Library.rawmakase"))?;
    cat.add_folder(&photos)?;
    Ok((dir, photos, cat))
}

fn photo_id(cat: &Catalog, name: &str) -> PhotoId {
    cat.photos()
        .unwrap()
        .into_iter()
        .find(|p| p.filename == name && p.master.is_none())
        .unwrap()
        .id
}

#[test]
fn write_target_rules_and_shared_stem_seeding() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let p = dir.path();

    // Unshared existing .xmp updated in place.
    let single = p.join("SINGLE.ARW");
    std::fs::write(&single, b"raw")?;
    let single_xmp = p.join("SINGLE.xmp");
    std::fs::write(&single_xmp, b"<x/>")?;
    assert_eq!(
        write_target(&single, SidecarNaming::FullExtension),
        WriteTarget {
            path: single_xmp,
            seed_from: None,
        }
    );

    // Uppercase .XMP preserved in place.
    let upper = p.join("UPPER.NEF");
    std::fs::write(&upper, b"raw")?;
    let upper_xmp = p.join("UPPER.XMP");
    std::fs::write(&upper_xmp, b"<x/>")?;
    assert_eq!(
        write_target(&upper, SidecarNaming::FullExtension),
        WriteTarget {
            path: upper_xmp,
            seed_from: None,
        }
    );

    // JPEG always uses .JPG.xmp even under StemForRaw.
    let jpg = p.join("SHOT.JPG");
    std::fs::write(&jpg, b"jpg")?;
    assert_eq!(
        write_target(&jpg, SidecarNaming::StemForRaw),
        WriteTarget {
            path: p.join("SHOT.JPG.xmp"),
            seed_from: None,
        }
    );

    // Shared stem (IMG_1.ARW + IMG_1.DNG + IMG_1.xmp) falls back to <file>.xmp
    // seeded from IMG_1.xmp, preserving foreign tags.
    let arw = p.join("IMG_1.ARW");
    let dng = p.join("IMG_1.DNG");
    let shared_xmp = p.join("IMG_1.xmp");
    std::fs::write(&arw, b"arw")?;
    std::fs::write(&dng, b"dng")?;
    let foreign_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="2"
    crs:Exposure2012="+1.00"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(&shared_xmp, foreign_xml)?;

    let target = write_target(&arw, SidecarNaming::StemForRaw);
    assert_eq!(
        target,
        WriteTarget {
            path: p.join("IMG_1.ARW.xmp"),
            seed_from: Some(shared_xmp.clone()),
        }
    );

    let data = SidecarMetadata {
        rating: 5,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let outcome = write_file(
        &arw,
        true,
        SidecarNaming::StemForRaw,
        &data,
        SidecarFields::RATING,
    )?;
    assert_eq!(outcome, WriteOutcome::Written(p.join("IMG_1.ARW.xmp")));
    let written = std::fs::read_to_string(p.join("IMG_1.ARW.xmp"))?;
    assert!(written.contains("crs:Exposure2012=\"+1.00\""), "{written}");
    assert!(written.contains("xmp:Rating=\"5\""), "{written}");
    // Shared stem sidecar left untouched!
    assert_eq!(std::fs::read_to_string(&shared_xmp)?, foreign_xml);

    // Malformed shared stem seed refuses with Err rather than creating a blank
    // shadowing <file>.xmp.
    let bad_arw = p.join("BAD.ARW");
    let bad_dng = p.join("BAD.DNG");
    let bad_xmp = p.join("BAD.xmp");
    std::fs::write(&bad_arw, b"arw")?;
    std::fs::write(&bad_dng, b"dng")?;
    std::fs::write(&bad_xmp, b"<not valid xml")?;
    assert!(
        write_file(
            &bad_arw,
            true,
            SidecarNaming::FullExtension,
            &data,
            SidecarFields::ALL
        )
        .is_err()
    );
    assert!(!p.join("BAD.ARW.xmp").exists());

    // Oversized (>16 MB) shared stem seed also refuses with Err.
    let big_arw = p.join("BIG.ARW");
    let big_dng = p.join("BIG.DNG");
    let big_xmp = p.join("BIG.xmp");
    std::fs::write(&big_arw, b"arw")?;
    std::fs::write(&big_dng, b"dng")?;
    std::fs::File::create(&big_xmp)?.set_len((MAX_SIDECAR_BYTES + 1) as u64)?;
    assert!(
        write_file(
            &big_arw,
            true,
            SidecarNaming::FullExtension,
            &data,
            SidecarFields::ALL
        )
        .is_err()
    );
    assert!(!p.join("BIG.ARW.xmp").exists());

    Ok(())
}

#[test]
fn offline_and_missing_photos_create_no_orphan_sidecars() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let gone = dir.path().join("GONE.ARW");
    let data = SidecarMetadata {
        rating: 3,
        ..Default::default()
    };

    assert_eq!(
        write_file(
            &gone,
            false,
            SidecarNaming::FullExtension,
            &data,
            SidecarFields::ALL
        )?,
        WriteOutcome::Offline(gone.clone())
    );
    assert!(!dir.path().join("GONE.ARW.xmp").exists());

    assert_eq!(
        write_file(
            &gone,
            true,
            SidecarNaming::FullExtension,
            &data,
            SidecarFields::ALL
        )?,
        WriteOutcome::Missing(gone.clone())
    );
    assert!(!dir.path().join("GONE.ARW.xmp").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn unix_permissions_honor_umask_for_new_and_preserve_existing_mode() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir()?;
    let photo = dir.path().join("MODE.ARW");
    std::fs::write(&photo, b"raw")?;
    let data = SidecarMetadata {
        rating: 2,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };

    let WriteOutcome::Written(xmp) = write_file(
        &photo,
        true,
        SidecarNaming::FullExtension,
        &data,
        SidecarFields::ALL,
    )?
    else {
        panic!("expected Written");
    };
    let mode = std::fs::metadata(&xmp)?.permissions().mode() & 0o777;
    // Standard umask (0o022 or 0o002) leaves group/world read bits; tempfile
    // would have forced 0o600. Compare against a fresh OpenOptions file so the
    // test is accurate under any umask.
    let probe = dir.path().join("umask-probe");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    let expected_new = std::fs::metadata(&probe)?.permissions().mode() & 0o777;
    assert_eq!(mode, expected_new);

    // Explicit 0o644 on existing sidecar is preserved after merge.
    std::fs::set_permissions(&xmp, std::fs::Permissions::from_mode(0o644))?;
    let updated = SidecarMetadata {
        rating: 5,
        now: "2026-12-02T12:01:00Z".into(),
        ..Default::default()
    };
    let WriteOutcome::Written(xmp2) = write_file(
        &photo,
        true,
        SidecarNaming::FullExtension,
        &updated,
        SidecarFields::RATING,
    )?
    else {
        panic!("expected Written");
    };
    assert_eq!(xmp2, xmp);
    assert_eq!(std::fs::metadata(&xmp)?.permissions().mode() & 0o777, 0o644);
    Ok(())
}

#[test]
fn transactional_queue_cas_and_atomic_snapshot_never_lose_updates() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    let copy = cat.create_virtual_copy(a)?;

    // Off by default: edits enqueue nothing.
    assert_eq!(cat.sidecar_settings()?, SidecarSettings::default());
    cat.set_metadata(a, 3, 0, "")?;
    assert!(cat.pending_sidecars()?.is_empty());

    // Turn auto_write on.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;

    // Virtual copy edits never enqueue.
    cat.set_metadata(copy, 5, 1, "Red")?;
    cat.set_text(&[copy], TextField::Title, "Copy title")?;
    assert!(cat.pending_sidecars()?.is_empty());

    // Master rating edit enqueues RATING only.
    cat.set_metadata(a, 4, 0, "")?;
    let listed = cat.pending_sidecars()?;
    assert_eq!(listed.len(), 1);
    let (id, listed_seq) = listed[0];
    assert_eq!(id, a);

    // Dirty a SECOND field group (TITLE) between `pending_sidecars()` listing
    // and `sidecar_snapshot()`: snapshot must capture BOTH groups and the new seq!
    cat.set_text(&[a], TextField::Title, "Sunrise")?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-02T12:00:00Z")?
        .expect("master snapshot");
    let (snap_seq, snap_fields) = snap.pending.expect("pending row");
    assert!(snap_seq > listed_seq);
    assert_eq!(snap_fields, SidecarFields::RATING | SidecarFields::TITLE);
    assert_eq!(snap.data.rating, 4);
    assert_eq!(
        snap.data.descriptive.title,
        Some(Value::Set(LangAlt::new("Sunrise")))
    );

    // Write using snapshot fields, then CAS-complete with snap_seq.
    write_file(
        &snap.path,
        true,
        SidecarNaming::FullExtension,
        &snap.data,
        snap_fields,
    )?;
    assert!(cat.complete_sidecar_write(a, snap_seq)?);
    assert!(cat.pending_sidecars()?.is_empty());

    // Delete-and-reinsert race: new edit gets a strictly larger seq (never reused).
    cat.set_metadata(a, 5, 0, "")?;
    let (_, re_seq) = cat.pending_sidecars()?[0];
    assert!(re_seq > snap_seq);
    // Stale CAS with old snap_seq fails and preserves the new row.
    assert!(!cat.complete_sidecar_write(a, snap_seq)?);
    assert_eq!(cat.pending_sidecars()?, vec![(a, re_seq)]);

    // Turning auto_write off clears sidecar_pending in the same transaction.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: false,
        write_develop: false,
        naming: SidecarNaming::StemForRaw,
    })?;
    assert!(cat.pending_sidecars()?.is_empty());
    assert_eq!(
        cat.sidecar_settings()?,
        SidecarSettings {
            auto_write: false,
            write_develop: false,
            naming: SidecarNaming::StemForRaw,
        }
    );
    Ok(())
}

#[test]
fn keyword_operations_and_undo_enqueue_all_affected_masters() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    let b = photo_id(&cat, "b.JPG");
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;

    // Hierarchy: Europe -> Portugal -> Lisbon; photo `a` tagged with Lisbon.
    cat.add_keywords(
        &[a],
        &[vec!["Europe".into(), "Portugal".into(), "Lisbon".into()]],
    )?;
    let list = cat.keyword_list()?;
    let europe = list.iter().find(|k| k.name == "Europe").unwrap().id;
    let portugal = list.iter().find(|k| k.name == "Portugal").unwrap().id;

    // Clear pending before testing ancestor rename.
    let (_, seq) = cat.pending_sidecars()?[0];
    assert!(cat.complete_sidecar_write(a, seq)?);
    assert!(cat.pending_sidecars()?.is_empty());

    // Renaming ancestor `Europe` must enqueue grandchild-tagged photo `a`!
    let rename = cat.rename_keyword(europe, "Eurasia")?;
    assert_eq!(cat.pending_sidecars()?.len(), 1);
    let (_, seq) = cat.pending_sidecars()?[0];
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Undoing ancestor rename (`restore_keywords`) must also enqueue `a`!
    cat.restore_keywords(&rename.before)?;
    assert_eq!(cat.pending_sidecars()?.len(), 1);
    let (_, seq) = cat.pending_sidecars()?[0];
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Deleting `Portugal` collects tagged photo `a` BEFORE deleting photo_keywords.
    let deleted = cat.delete_keywords(&[portugal])?;
    assert_eq!(cat.pending_sidecars()?.len(), 1);
    let (_, seq) = cat.pending_sidecars()?[0];
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Undoing delete (`restore_keywords`) takes before ∪ after union and enqueues `a`!
    cat.restore_keywords(&deleted.before)?;
    assert_eq!(cat.pending_sidecars()?.len(), 1);
    // Photo `b` was never tagged with any of these keywords.
    assert!(cat.pending_sidecars()?.iter().all(|(p, _)| *p != b));
    Ok(())
}

#[test]
fn set_copy_as_master_apply_file_metadata_cascade_and_export_catalog() -> Result<()> {
    let (dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    let b = photo_id(&cat, "b.JPG");
    let copy = cat.create_virtual_copy(a)?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::StemForRaw,
    })?;

    // Dirty old master `a`.
    cat.set_metadata(a, 2, 0, "")?;
    assert_eq!(cat.pending_sidecars()?.len(), 1);

    // Set Copy as Master: deletes old master's pending row, queues ALL for new master!
    cat.set_copy_as_master(copy)?;
    let pending = cat.pending_sidecars()?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, copy);
    let snap = cat
        .sidecar_snapshot(copy, "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    assert_eq!(snap.pending.unwrap().1, SidecarFields::ALL);

    // apply_file_metadata neither enqueues `b` nor clears `copy`'s pending row!
    let read = crate::xmp::descriptive::Read {
        rating: Some(5),
        ..Default::default()
    };
    cat.apply_file_metadata(
        &[(b, PathBuf::from("b.JPG"), read.into())],
        &[],
        Merge::Overwrite,
        None,
    )?;
    let pending_after = cat.pending_sidecars()?;
    assert_eq!(pending_after.len(), 1);
    assert_eq!(pending_after[0].0, copy);

    // Export as Catalog prunes sidecar_pending and resets sidecar_auto_write to off
    // (preserving sidecar_naming).
    let exported_path = dir.path().join("Exported.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![copy, b]), &exported_path)?;
    let exported = Catalog::open(&exported_path)?;
    assert!(exported.pending_sidecars()?.is_empty());
    assert_eq!(
        exported.sidecar_settings()?,
        SidecarSettings {
            auto_write: false,
            write_develop: false,
            naming: SidecarNaming::StemForRaw,
        }
    );

    // ON DELETE CASCADE removes sidecar_pending when photo is deleted.
    cat.db.write(|w| {
        w.execute(sql!("DELETE FROM photos WHERE id=?"), &[&copy])?;
        Ok(())
    })?;
    assert!(cat.pending_sidecars()?.is_empty());
    Ok(())
}

#[test]
fn digests_are_invariant_across_sidecar_pending_enqueue_and_dequeue() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");

    let fam_before = digest::family(&cat.db, a)?.unwrap();
    let user_before = digest::user_state(&cat.db, a)?.unwrap();

    // Enqueue directly into sidecar_pending without modifying the photo itself.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    cat.db
        .write(|w| enqueue_if_auto(w, &[a], SidecarFields::RATING))?;
    assert_eq!(cat.pending_sidecar_count()?, 1);

    assert_eq!(digest::family(&cat.db, a)?.unwrap(), fam_before);
    assert_eq!(digest::user_state(&cat.db, a)?.unwrap(), user_before);

    let (_, seq) = cat.pending_sidecars()?[0];
    assert!(cat.complete_sidecar_write(a, seq)?);
    assert_eq!(digest::family(&cat.db, a)?.unwrap(), fam_before);
    assert_eq!(digest::user_state(&cat.db, a)?.unwrap(), user_before);
    Ok(())
}

#[test]
fn operation_lock_busy_and_unresolved_file_operations_defer_sidecar_writes() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;

    // Normally acquirable.
    let guard = cat.acquire_sidecar_write()?;
    assert!(matches!(guard, SidecarAcquire::Acquired(_)));

    // Holding a second lock from the same process via a second handle causes Busy.
    let second = Catalog::open(cat.location().clone())?;
    assert!(matches!(
        second.acquire_sidecar_write()?,
        SidecarAcquire::Busy
    ));
    drop(guard);
    assert!(matches!(
        second.acquire_sidecar_write()?,
        SidecarAcquire::Acquired(_)
    ));

    // An unresolved file_operations row defers with Unresolved.
    let computer = cat.opener().computer.id.clone();
    let zero_digest = "0".repeat(64);
    let preconditions = format!(
        r#"{{"master":1,"rows":[1],"placement":"{zero_digest}","user_state":"{zero_digest}","folder":1,"folder_path":null,"to":null}}"#
    );
    cat.db.write(|w| {
        w.execute(
            sql!(
                "INSERT INTO file_operations(batch, computer, kind, state, preconditions, created_at)
                 VALUES ('b1', ?, 'move_photos', 'needs_recovery', ?, '2026-12-02T00:00:00Z')"
            ),
            &[&computer, &preconditions],
        )?;
        Ok(())
    })?;
    assert!(matches!(
        cat.acquire_sidecar_write()?,
        SidecarAcquire::Unresolved
    ));
    Ok(())
}

#[test]
fn shift_capture_and_restore_metadata_enqueue_exact_field_masks() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    cat.set_capture(
        a,
        &Capture {
            captured: "2026-05-01T10:00:00".into(),
            subsec: None,
            offset: None,
        },
    )?;
    let snap_before = cat.metadata_snapshot(&[a])?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;

    assert_eq!(cat.shift_capture(&[a], 3600)?, 1);
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.unwrap();
    assert_eq!(fields, SidecarFields::CAPTURE);
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Undo via restore_metadata enqueues CAPTURE only.
    let snap_after = cat.metadata_snapshot(&[a])?;
    cat.restore_metadata(&snap_before, &snap_after)?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    assert_eq!(snap.pending.unwrap().1, SidecarFields::CAPTURE);

    // Undo back to None (no override): clear_location -> write -> undo -> write
    // must strip the cleared GPS attributes from the sidecar.
    let b = photo_id(&cat, "b.JPG");
    let snap_b_before = cat.metadata_snapshot(&[b])?;
    cat.clear_location(&[b])?;
    let snap_b = cat
        .sidecar_snapshot(b, "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    let (seq_b, fields_b) = snap_b.pending.unwrap();
    assert_eq!(fields_b, SidecarFields::LOCATION);
    write_file(
        &snap_b.path,
        true,
        SidecarNaming::FullExtension,
        &snap_b.data,
        fields_b,
    )?;
    assert!(cat.complete_sidecar_write(b, seq_b)?);
    let b_xmp = PathBuf::from(format!("{}.xmp", snap_b.path.display()));
    assert_eq!(
        crate::xmp::descriptive::read(&std::fs::read_to_string(&b_xmp)?)?.location,
        Some(crate::metadata::Location::Cleared)
    );

    let snap_b_after = cat.metadata_snapshot(&[b])?;
    cat.restore_metadata(&snap_b_before, &snap_b_after)?;
    let snap_b_undo = cat
        .sidecar_snapshot(b, "RAWmakase", "2026-12-02T12:01:00Z")?
        .unwrap();
    let (seq_b_undo, fields_b_undo) = snap_b_undo.pending.unwrap();
    assert_eq!(
        fields_b_undo,
        SidecarFields::LOCATION | SidecarFields::REVERT_LOCATION
    );
    write_file(
        &snap_b_undo.path,
        true,
        SidecarNaming::FullExtension,
        &snap_b_undo.data,
        fields_b_undo,
    )?;
    assert!(cat.complete_sidecar_write(b, seq_b_undo)?);
    assert_eq!(
        crate::xmp::descriptive::read(&std::fs::read_to_string(&b_xmp)?)?.location,
        None
    );
    Ok(())
}

#[test]
fn set_note_never_enqueues_and_set_fields_enqueues_only_changed_texts() -> Result<()> {
    let (_dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;

    // Private notes stay in the catalog only and never enqueue a sidecar write.
    let before_note = cat.metadata_snapshot(&[a])?;
    cat.set_note(&[a], "Client asked for warmer shadows")?;
    assert_eq!(cat.pending_sidecar_count()?, 0);

    // Undoing a note-only edit also enqueues nothing.
    let after_note = cat.metadata_snapshot(&[a])?;
    cat.restore_metadata(&before_note, &after_note)?;
    assert_eq!(cat.pending_sidecar_count()?, 0);

    // set_fields with note only enqueues nothing.
    cat.set_fields(&[a], &[], Some("Private note via set_fields"))?;
    assert_eq!(cat.pending_sidecar_count()?, 0);

    // set_fields with Title + Note enqueues ONLY TITLE, and the written sidecar
    // contains the title and never the private note.
    cat.set_fields(
        &[a],
        &[(TextField::Title, "Sunset".into())],
        Some("Secret client note"),
    )?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-02T12:00:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("Title change must enqueue");
    assert_eq!(fields, SidecarFields::TITLE);
    write_file(
        &snap.path,
        true,
        SidecarNaming::FullExtension,
        &snap.data,
        fields,
    )?;
    assert!(cat.complete_sidecar_write(a, seq)?);
    let written = std::fs::read_to_string(format!("{}.xmp", snap.path.display()))?;
    assert!(written.contains("Sunset"));
    assert!(!written.contains("Secret client note"));

    // Calling set_fields with the same Title and a new Caption enqueues ONLY CAPTION.
    cat.set_fields(
        &[a],
        &[
            (TextField::Title, "Sunset".into()),
            (TextField::Caption, "At the pier".into()),
        ],
        Some("Updated private note"),
    )?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-02T12:01:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("Caption change must enqueue");
    assert_eq!(fields, SidecarFields::CAPTION);
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Unchanged Title + changed Note enqueues nothing.
    cat.set_fields(
        &[a],
        &[(TextField::Title, "Sunset".into())],
        Some("Another private note"),
    )?;
    assert_eq!(cat.pending_sidecar_count()?, 0);
    Ok(())
}

#[test]
fn develop_sidecar_opt_in_enqueue_clear_disable_and_orientation_restore() -> Result<()> {
    let (dir, _photos, mut cat) = test_catalog()?;
    let a = photo_id(&cat, "a.ARW");
    let copy = cat.create_virtual_copy(a)?;
    let path_a = cat.photos()?.into_iter().find(|p| p.id == a).unwrap().path;
    let source_a = crate::storage::Identity::read(&path_a)?;
    let mut recipe = crate::model::recipe::Recipe {
        exposure: 1.0,
        ..Default::default()
    };
    let export = crate::export_settings::ExportOptions::default();

    // Opt-in: auto_write=true, write_develop=false -> Develop saves enqueue nothing.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    cat.save_edit(
        a,
        &path_a,
        &source_a,
        &recipe,
        &export,
        super::super::HistoryUpdate::Keep,
    )?;
    assert!(cat.pending_sidecars()?.is_empty());

    // Enable write_develop: master save enqueues DEVELOP, virtual copy does not.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;
    cat.save_edit(
        copy,
        &path_a,
        &source_a,
        &recipe,
        &export,
        super::super::HistoryUpdate::Keep,
    )?;
    assert!(cat.pending_sidecars()?.is_empty());

    recipe.exposure = 1.5;
    cat.save_edit(
        a,
        &path_a,
        &source_a,
        &recipe,
        &export,
        super::super::HistoryUpdate::Keep,
    )?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-25T12:00:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("DEVELOP queued");
    assert_eq!(fields, SidecarFields::DEVELOP);
    assert!(snap.edit.recipe.is_some());
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Clear edit enqueues DEVELOP | REVERT_DEVELOP.
    cat.change_edits(
        &[super::super::EditChange::Clear(super::super::EditToClear {
            id: a,
            original: (&path_a).into(),
            source: &source_a,
        })],
    )?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-25T12:01:00Z")?
        .unwrap();
    let (_, fields) = snap.pending.expect("clear queued");
    assert_eq!(
        fields,
        SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP
    );

    // Turning write_develop off strips DEVELOP bits while keeping queued metadata bits.
    cat.set_metadata(a, 5, 0, "")?;
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::StemForRaw,
    })?;
    let snap = cat
        .sidecar_snapshot(a, "RAWmakase", "2026-12-25T12:02:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("RATING preserved");
    assert_eq!(fields, SidecarFields::RATING);
    assert!(cat.complete_sidecar_write(a, seq)?);

    // Re-enable write_develop and verify Set Copy as Master on an edited copy
    // queues ALL_WITH_DEVELOP (no REVERT), while promoting an unedited copy
    // queues ALL_WITH_DEVELOP | REVERT_DEVELOP so the old master's crs:* clears.
    cat.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;
    let unedited_copy = cat.create_virtual_copy(a)?;
    cat.set_copy_as_master(copy)?;
    let snap = cat
        .sidecar_snapshot(copy, "RAWmakase", "2026-12-25T12:03:00Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("promoted edited master queued");
    assert_eq!(fields, SidecarFields::ALL_WITH_DEVELOP);
    assert!(snap.write_develop);
    assert!(cat.complete_sidecar_write(copy, seq)?);

    cat.set_copy_as_master(unedited_copy)?;
    let snap = cat
        .sidecar_snapshot(unedited_copy, "RAWmakase", "2026-12-25T12:03:30Z")?
        .unwrap();
    let (seq, fields) = snap.pending.expect("promoted unedited master queued");
    assert_eq!(
        fields,
        SidecarFields::ALL_WITH_DEVELOP | SidecarFields::REVERT_DEVELOP
    );
    assert!(cat.complete_sidecar_write(unedited_copy, seq)?);

    // Read Metadata from Files with tiff:Orientation does NOT enqueue echo writes,
    // updates photos.orientation, and Undo restores orientation WITHOUT queuing an
    // echo DEVELOP write that would overwrite or wipe the external sidecar.
    let read = FileMetadata {
        descriptive: crate::xmp::descriptive::Read {
            orientation: Some(crate::model::orientation::Orientation::from_exif(6)),
            ..Default::default()
        },
        develop: None,
        sidecar_only: false,
    };
    let written = cat.apply_file_metadata_with_edits(
        &[(unedited_copy, path_a.clone(), read)],
        &[],
        Merge::Overwrite,
        None,
        Vec::new(),
        &Default::default(),
    )?;
    assert!(cat.pending_sidecars()?.is_empty(), "no echo write on read");
    assert_eq!(
        cat.edit_record(unedited_copy)?.orientation,
        Some(crate::model::orientation::Orientation::from_exif(6))
    );
    assert_eq!(written.changes.len(), 1);
    let before_edits: Vec<_> = written.changes.iter().map(|(b, _)| b.clone()).collect();
    let after_edits: Vec<_> = written.changes.iter().map(|(_, a)| a.clone()).collect();
    cat.restore_metadata_with_edits(&[], &[], &[], &[], &before_edits, &after_edits)?;
    assert_eq!(cat.edit_record(unedited_copy)?.orientation, None);
    assert!(
        cat.pending_sidecars()?.is_empty(),
        "no echo DEVELOP write on Undo of Read Metadata from Files"
    );

    // Embedded XMP tiff:Orientation in a JPEG is ignored (EXIF wins per MWG),
    // while sidecar tiff:Orientation IS read.
    let jpg = dir.path().join("orient.jpg");
    let embedded_xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"3\" tiff:Orientation=\"6\"/></rdf:RDF></x:xmpmeta>";
    let mut payload = Vec::from(crate::xml::ns::JPEG_HEADER);
    payload.extend_from_slice(embedded_xmp);
    let len = (payload.len() + 2) as u16;
    let mut jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg_bytes.extend_from_slice(&len.to_be_bytes());
    jpeg_bytes.extend_from_slice(&payload);
    jpeg_bytes.extend_from_slice(&[0xFF, 0xD9]);
    std::fs::write(&jpg, jpeg_bytes)?;
    let (emb_meta, _) = read_file(&jpg, |_| None);
    let emb_meta = emb_meta.expect("embedded XMP read");
    assert_eq!(emb_meta.descriptive.rating, Some(3));
    assert_eq!(emb_meta.descriptive.orientation, None);
    std::fs::write(
        dir.path().join("orient.jpg.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="8"/></rdf:RDF></x:xmpmeta>"#,
    )?;
    let (sidecar_meta, _) = read_file(&jpg, |_| None);
    assert_eq!(
        sidecar_meta.unwrap().descriptive.orientation,
        Some(crate::model::orientation::Orientation::from_exif(8))
    );

    // Export as Catalog resets both auto_write and write_develop to false.
    let exported_path = dir.path().join("ExportedDev.rawmakase");
    cat.export_catalog(&ExportScope::Photos(vec![unedited_copy]), &exported_path)?;
    let exported = Catalog::open(&exported_path)?;
    assert_eq!(
        exported.sidecar_settings()?,
        SidecarSettings {
            auto_write: false,
            write_develop: false,
            naming: SidecarNaming::StemForRaw,
        }
    );
    Ok(())
}

#[cfg(target_vendor = "apple")]
#[test]
fn sidecar_write_handles_macos_smb_enotsup_and_cleans_up_on_sync_error() -> Result<()> {
    use crate::storage::sync_faults::{SyncFault, with_sync_fault};

    let dir = tempfile::tempdir()?;
    let raw = dir.path().join("IMG_1826.ARW");
    std::fs::write(&raw, b"synthetic raw")?;
    let xmp_path = dir.path().join("IMG_1826.xmp");

    let mut data = SidecarMetadata {
        rating: 4,
        now: "2026-12-30T00:00:00Z".into(),
        ..Default::default()
    };

    // macOS SMB F_FULLFSYNC ENOTSUP (45) falls back to plain fsync and publishes cleanly.
    let (outcome, calls) = with_sync_fault(
        SyncFault {
            full_errno: Some(45),
            plain_errno: None,
        },
        || {
            write_file(
                &raw,
                true,
                SidecarNaming::StemForRaw,
                &data,
                SidecarFields::RATING,
            )
        },
    );
    assert_eq!(outcome?, WriteOutcome::Written(xmp_path.clone()));
    assert!(calls.full >= 2 && calls.plain == calls.full, "{calls:?}");
    let written = std::fs::read_to_string(&xmp_path)?;
    assert!(written.contains("xmp:Rating=\"4\""), "{written}");
    let leftover: Vec<_> = std::fs::read_dir(dir.path())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
        .collect();
    assert!(leftover.is_empty(), "leftover partial files: {leftover:?}");

    // Non-ENOTSUP sync error (EIO = 5) fails fatally without fallback, cleans up .partial,
    // and preserves the previously written sidecar.
    data.rating = 1;
    let (err, calls) = with_sync_fault(
        SyncFault {
            full_errno: Some(5),
            plain_errno: None,
        },
        || {
            write_file(
                &raw,
                true,
                SidecarNaming::StemForRaw,
                &data,
                SidecarFields::RATING,
            )
        },
    );
    assert!(err.is_err());
    assert!(calls.full >= 1 && calls.plain == 0, "{calls:?}");
    assert!(std::fs::read_to_string(&xmp_path)?.contains("xmp:Rating=\"4\""));
    let leftover: Vec<_> = std::fs::read_dir(dir.path())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
        .collect();
    assert!(leftover.is_empty(), "leftover partial files: {leftover:?}");
    Ok(())
}

#[test]
fn xmp_dm_pick_round_trips_through_catalog_sidecar_write_and_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let jpg = dir.path().join("flag.jpg");
    let embedded_xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmpDM=\"http://ns.adobe.com/xmp/1.0/DynamicMedia/\" xmpDM:pick=\"1\"/></rdf:RDF></x:xmpmeta>";
    let mut payload = Vec::from(crate::xml::ns::JPEG_HEADER);
    payload.extend_from_slice(embedded_xmp);
    let len = (payload.len() + 2) as u16;
    let mut jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg_bytes.extend_from_slice(&len.to_be_bytes());
    jpeg_bytes.extend_from_slice(&payload);
    jpeg_bytes.extend_from_slice(&[0xFF, 0xD9]);
    std::fs::write(&jpg, jpeg_bytes)?;

    // Embedded xmpDM:pick="1" is read when no sidecar exists.
    let (emb, _) = read_file(&jpg, |_| None);
    assert_eq!(emb.expect("embedded read").descriptive.flag, Some(1));

    // Writing a rejected flag emits both xmpDM:pick="-1" and digiKam:PickLabel="1"
    // and overrides the embedded XMP via Read::or.
    let rejected = SidecarMetadata {
        creator_tool: "RAWmakase 0.15.0".into(),
        now: "2026-12-30T12:00:00Z".into(),
        flag: -1,
        ..Default::default()
    };
    let WriteOutcome::Written(sidecar_path) = write_file(
        &jpg,
        true,
        SidecarNaming::StemForRaw,
        &rejected,
        SidecarFields::ALL,
    )?
    else {
        panic!("expected sidecar write");
    };
    let written = std::fs::read_to_string(&sidecar_path)?;
    assert!(written.contains("xmpDM:pick=\"-1\""), "{written}");
    assert!(written.contains("digiKam:PickLabel=\"1\""), "{written}");
    let (after_reject, _) = read_file(&jpg, |_| None);
    assert_eq!(
        after_reject.expect("sidecar read").descriptive.flag,
        Some(-1)
    );

    // Unflagging writes xmpDM:pick="0" and overrides the embedded xmpDM:pick="1".
    let unflagged = SidecarMetadata {
        flag: 0,
        ..rejected
    };
    assert_eq!(
        write_file(
            &jpg,
            true,
            SidecarNaming::StemForRaw,
            &unflagged,
            SidecarFields::FLAG,
        )?,
        WriteOutcome::Written(sidecar_path.clone())
    );
    let written = std::fs::read_to_string(&sidecar_path)?;
    assert!(written.contains("xmpDM:pick=\"0\""), "{written}");
    let (after_unflag, _) = read_file(&jpg, |_| None);
    assert_eq!(after_unflag.expect("unflag read").descriptive.flag, Some(0));
    Ok(())
}
