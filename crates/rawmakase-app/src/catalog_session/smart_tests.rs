//! Issue 998: smart collections' members over a real catalog: per entry,
//! with keyword ancestors and synonyms, folder paths, static collection names
//! and edit facts.
use super::*;
use crate::catalog::{Catalog, CatalogLocation};
use crate::catalog_session::DescriptiveEdit;
use crate::collection_rules::{Combine, Item, Rule, lua::Value};
use crate::metadata::TextField;

fn session() -> Result<(tempfile::TempDir, CatalogSession, Vec<PhotoId>)> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("trips").join("Kyoto");
    std::fs::create_dir_all(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::new(8, 8).save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
    let ids = session.photos().iter().map(|p| p.id).collect();
    Ok((directory, session, ids))
}

fn clock() -> Clock {
    Clock {
        today: Date::from_ymd(2026, 11, 17),
        week_start: 0,
    }
}

fn rule(criteria: &str, operation: &str, value: Option<Value>) -> Group {
    Group::new(
        Combine::Intersect,
        vec![Item::Rule(Rule::new(criteria, operation, value))],
    )
}
fn text(s: &str) -> Option<Value> {
    Some(Value::Str(s.into()))
}

/// The members of one smart collection with `group`'s rules.
fn members(
    session: &CatalogSession,
    group: &Group,
    synonyms: &Synonyms,
) -> Result<HashSet<PhotoId>> {
    let id = CollectionId(1);
    let mut found = evaluate(
        session.catalog(),
        &[(id, Ok(group.clone()))],
        &HashSet::new(),
        &clock(),
        synonyms,
        &AtomicBool::new(false),
    )?;
    Ok(found.remove(&id).unwrap().expect("supported"))
}

#[test]
fn copies_are_matched_with_their_own_metadata() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let copy = session.create_virtual_copy(ids[0], None)?.value;
    session.set_ratings(&[(ids[0], 5, 0, String::new()), (copy, 1, 0, String::new())])?;
    let five = rule("rating", "==", Some(Value::Number(5.)));
    assert_eq!(
        members(&session, &five, &Synonyms::new())?,
        HashSet::from([ids[0]])
    );
    let zero = rule("rating", "==", Some(Value::Number(0.)));
    assert_eq!(
        members(&session, &zero, &Synonyms::new())?,
        HashSet::from([ids[1]])
    );
    Ok(())
}

#[test]
fn keywords_match_ancestors_and_synonyms_and_folders_their_whole_path() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    session.edit_descriptive(
        &[ids[0]],
        crate::catalog_session::DescriptiveEdit::AddKeywords(vec![vec![
            "Places".into(),
            "Japan".into(),
        ]]),
    )?;
    let japan = session
        .catalog()
        .keyword_tree()?
        .into_iter()
        .find(|k| k.name == "Japan")
        .unwrap()
        .id;
    let synonyms = Synonyms::from([(japan, vec!["Nippon".to_string()])]);
    for value in ["Places", "Japan", "Nippon"] {
        let group = rule("keywords", "words", text(value));
        assert_eq!(
            members(&session, &group, &synonyms)?,
            HashSet::from([ids[0]]),
            "{value}"
        );
    }
    let without = rule("keywords", "empty", None);
    assert_eq!(
        members(&session, &without, &synonyms)?,
        HashSet::from([ids[1]])
    );
    let trips = rule("folder", "words", text("trips"));
    assert_eq!(members(&session, &trips, &synonyms)?.len(), 2);
    Ok(())
}

#[test]
fn titles_creators_and_static_collection_names_are_matched() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    session.edit_descriptive(
        &[ids[1]],
        DescriptiveEdit::Text(TextField::Title, "Red fox".into()),
    )?;
    session.edit_descriptive(&[ids[0]], DescriptiveEdit::Creators(vec!["Ann Lee".into()]))?;
    let quick = session.ensure_quick_collection()?;
    session.change_collection(quick, &[ids[0]], &[])?;
    let no = Synonyms::new();
    assert_eq!(
        members(&session, &rule("title", "words", text("fox")), &no)?,
        HashSet::from([ids[1]])
    );
    assert_eq!(
        members(&session, &rule("creator", "==", text("ann lee")), &no)?,
        HashSet::from([ids[0]])
    );
    // The Quick Collection is Lightroom's own, not a static collection by name.
    let named = rule("collection", "any", text("quick"));
    assert!(members(&session, &named, &no)?.is_empty());
    Ok(())
}

/// Review, round 1: Any Searchable Text and Metadata search every text
/// field the catalog keeps, the copyright included.
#[test]
fn searchable_text_and_metadata_find_the_copyright() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    session.edit_descriptive(
        &[ids[1]],
        DescriptiveEdit::Text(TextField::Copyright, "© Zanzibar Studio".into()),
    )?;
    let no = Synonyms::new();
    for criteria in ["all", "metadata"] {
        let found = members(&session, &rule(criteria, "any", text("zanzibar")), &no)?;
        assert_eq!(found, HashSet::from([ids[1]]), "{criteria}");
        let none = members(&session, &rule(criteria, "noneOf", text("zanzibar")), &no)?;
        assert_eq!(none, HashSet::from([ids[0]]), "{criteria}");
    }
    Ok(())
}

/// Review, round 2: GPS Data rules see a location the catalog keeps or
/// cleared.
#[test]
fn gps_data_rules_see_stored_locations() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let db = session.catalog_mut_for_tests().db_for_tests();
    db.execute(
        "INSERT INTO photo_location(photo, lat, lon) VALUES (?, 35.0, 135.7)",
        [ids[0].0],
    )?;
    db.execute(
        "INSERT INTO photo_location(photo, cleared) VALUES (?, 1)",
        [ids[1].0],
    )?;
    let no = Synonyms::new();
    let yes = Some(Value::Bool(true));
    assert_eq!(
        members(&session, &rule("hasGPSData", "==", yes.clone()), &no)?,
        HashSet::from([ids[0]])
    );
    assert_eq!(
        members(&session, &rule("hasGPSData", "!=", yes), &no)?,
        HashSet::from([ids[1]])
    );
    Ok(())
}

#[test]
fn edit_facts_are_read_when_a_rule_asks() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let photo = session.photos()[0].clone();
    let mut recipe = crate::model::recipe::Recipe {
        crop: [0.1, 0.1, 0.9, 0.9],
        ..Default::default()
    };
    recipe.effects.monochrome = true;
    session.save_edit(
        photo.id,
        &photo.path,
        &crate::storage::Identity::read(&photo.path)?,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    // A Lightroom edit with neither.
    session.catalog().db_for_tests().execute(
        "UPDATE photos SET lightroom_develop = 's = { HasCrop = false, Exposure2012 = 0.5 }' WHERE id = ?",
        [ids[1].0],
    )?;
    let no = Synonyms::new();
    let yes = Some(Value::Bool(true));
    assert_eq!(
        members(&session, &rule("cropped", "isTrue", yes.clone()), &no)?,
        HashSet::from([ids[0]])
    );
    assert_eq!(
        members(&session, &rule("treatment", "==", text("grayscale")), &no)?,
        HashSet::from([ids[0]])
    );
    assert_eq!(
        members(&session, &rule("hasAdjustments", "isTrue", yes), &no)?.len(),
        2
    );
    // Saved just now: "in the last 2 days" of today's local date.
    let mut recent = Rule::new("touchTime", "inLast", Some(Value::Number(2.)));
    recent.units = Some("days".into());
    let recent = Group::new(Combine::Intersect, vec![Item::Rule(recent)]);
    let today = Clock {
        today: crate::platform::clock::clock().today,
        week_start: 0,
    };
    let id = CollectionId(1);
    let found = evaluate(
        session.catalog(),
        &[(id, Ok(recent))],
        &HashSet::new(),
        &today,
        &no,
        &AtomicBool::new(false),
    )?;
    assert_eq!(found[&id].as_ref().unwrap(), &HashSet::from([ids[0]]));
    Ok(())
}

#[test]
fn an_unsupported_rule_lists_no_photos_with_its_reason() -> Result<()> {
    let (_d, session, _) = session()?;
    let likes = rule("likes", "isTrue", Some(Value::Bool(true)));
    let five = rule("rating", ">=", Some(Value::Number(5.)));
    let found = evaluate(
        session.catalog(),
        &[(CollectionId(1), Ok(likes)), (CollectionId(2), Ok(five))],
        &HashSet::new(),
        &clock(),
        &Synonyms::new(),
        &AtomicBool::new(false),
    )?;
    assert_eq!(
        found[&CollectionId(1)].as_ref().unwrap_err().criteria,
        "likes"
    );
    assert!(found[&CollectionId(2)].as_ref().unwrap().is_empty());
    Ok(())
}

/// Polls `session` until its smart status is no longer pending.
fn settled(session: &mut CatalogSession, clock: &Clock) -> Members {
    let started = std::time::Instant::now();
    loop {
        match session.smart_status(clock) {
            SmartStatus::Pending => {}
            SmartStatus::Ready(members) => return members.clone(),
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Adds smart collection `name` with `rules` (None: Lightroom text that
/// can't be read) to the catalog, as an import does, and lists it.
fn add_smart(
    session: &mut CatalogSession,
    name: &str,
    rules: Option<&Group>,
) -> Result<CollectionId> {
    let catalog = session.catalog_mut_for_tests();
    let id: i64 = catalog.db_for_tests().query_row(
        "INSERT INTO collections(name, parent, kind)
         VALUES (?, NULL, 'com.adobe.ag.library.smart_collection') RETURNING id",
        [name],
        |r| r.get(0),
    )?;
    let id = CollectionId(id);
    let rules = match rules {
        Some(group) => crate::catalog::SmartRules::new(group),
        None => crate::catalog::SmartRules::from_lightroom("s = { os.exit() }"),
    };
    catalog.set_smart_rules(id, &rules)?;
    session.reload()?;
    Ok(id)
}

/// A result worked out for an older revision or day is never shown: the
/// status is pending until the job for the current one ends.
#[test]
fn members_follow_the_revision_and_the_day() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::None);
    let id = add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    let broken = add_smart(&mut session, "Broken", None)?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    let members = settled(&mut session, &clock());
    assert!(members[&id].as_ref().unwrap().is_empty());
    let why = members[&broken].as_ref().unwrap_err().to_string();
    assert!(why.starts_with("Its rules can't be read"), "{why}");
    // A rating changed while nothing runs, and again while the job runs.
    session.set_ratings(&[(ids[0], 5, 0, String::new())])?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    session.set_ratings(&[(ids[1], 5, 0, String::new())])?;
    let both = settled(&mut session, &clock());
    assert_eq!(
        both[&id].as_ref().unwrap(),
        &HashSet::from([ids[0], ids[1]])
    );
    // Another day: worked out again.
    let tomorrow = Clock {
        today: Date(clock().today.0 + 1),
        ..clock()
    };
    assert_eq!(session.smart_status(&tomorrow), SmartStatus::Pending);
    settled(&mut session, &tomorrow);
    Ok(())
}

/// Review, round 1: one worker at a time. A job that no longer applies is
/// cancelled and waited for, never left running beside its replacement, and
/// a cancelled evaluation stops without members.
#[test]
fn a_superseded_job_is_cancelled_not_doubled() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    let first = session
        .smart
        .job
        .as_ref()
        .map(|j| (j.at, j.cancel.clone()))
        .unwrap();
    session.set_ratings(&[(ids[0], 5, 0, String::new())])?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    match &session.smart.job {
        // Still running: told to stop, and not replaced yet.
        Some(job) if job.at == first.0 => assert!(first.1.load(Ordering::Relaxed)),
        // It had ended: the job now is the current revision's.
        Some(job) => assert_eq!(job.at.0, session.query_revision()),
        None => panic!("a job runs for the current revision"),
    }
    let members = settled(&mut session, &clock());
    assert_eq!(
        members.values().next().unwrap().as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    // Cancelled before it starts: nothing is worked out.
    let stopped = evaluate(
        session.catalog(),
        &[(
            CollectionId(9),
            Ok(rule("rating", ">=", Some(Value::Number(0.)))),
        )],
        &HashSet::new(),
        &clock(),
        &Synonyms::new(),
        &AtomicBool::new(true),
    )?;
    assert!(stopped.is_empty());
    Ok(())
}

/// The worker reads the keywords' Lightroom synonyms from the catalog.
#[test]
fn keyword_rules_match_synonyms_stored_in_the_catalog() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    session.edit_descriptive(
        &[ids[0]],
        DescriptiveEdit::AddKeywords(vec![vec!["Japan".into()]]),
    )?;
    session.catalog_mut_for_tests().db_for_tests().execute(
        "INSERT INTO keyword_synonyms(keyword, name) SELECT id, 'Nippon' FROM keywords WHERE name='Japan'",
        [],
    )?;
    let id = add_smart(
        &mut session,
        "Nippon",
        Some(&rule("keywords", "any", text("nippon"))),
    )?;
    assert_eq!(
        settled(&mut session, &clock())[&id].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    Ok(())
}

/// A catalog that can't be read gives an error and no members, until the
/// revision changes. Unix only: Windows doesn't delete an open file.
#[cfg(unix)]
#[test]
fn a_failed_evaluation_keeps_no_members() -> Result<()> {
    let (directory, mut session, _) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    settled(&mut session, &clock());
    session.note_external_change([PhotoId(1)]);
    // The worker opens the catalog file, which is gone.
    std::fs::remove_file(directory.path().join("library.rawmakase"))?;
    let started = std::time::Instant::now();
    let error = loop {
        match session.smart_status(&clock()) {
            SmartStatus::Pending => {}
            SmartStatus::Failed(error) => break error.to_string(),
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert!(
        error.starts_with("Smart collections could not be read"),
        "{error}"
    );
    Ok(())
}

/// The end-to-end cost at 100,000 photos (issue 998): reading what rules
/// read, building entries and evaluating 20 smart collections. Run with
/// `cargo test --release smart_collections_at_100k -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark"]
fn smart_collections_at_100k() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("bench.rawmakase");
    let catalog = Catalog::create(&path)?;
    {
        let db = catalog.db_for_tests();
        db.execute_batch(
            "BEGIN;
             INSERT INTO roots(id, original_path) VALUES (1, '/photos');
             INSERT INTO folders(id, root, relative_path) VALUES (1, 1, 'trips');",
        )?;
        let mut photo = db.prepare(
            "INSERT INTO photos(id, folder, filename, original_path, captured, rating, label)
             VALUES (?, 1, ?, ?, ?, ?, ?)",
        )?;
        let mut info = db.prepare(
            "INSERT INTO photo_info(photo, camera, lens, focal, aperture, exposure, iso, width, height)
             VALUES (?, 'X-T5', 'XF23mm', 23, 2.8, 0.004, 400, 6000, 4000)",
        )?;
        let mut keyword = db.prepare("INSERT INTO photo_keywords(photo, keyword) VALUES (?, ?)")?;
        db.execute_batch(
            "INSERT INTO keywords(id, name, parent) VALUES (1, 'Places', NULL), (2, 'Japan', 1), (3, 'Kyoto', 2);",
        )?;
        for id in 1..=100_000i64 {
            let name = format!("IMG_{id:06}.RAF");
            let day = 1 + id % 28;
            photo.execute(rusqlite::params![
                id,
                name,
                format!("/photos/trips/{name}"),
                format!("2026-10-{day:02}T12:00:00"),
                id % 6,
                ["", "Red", "Green"][(id % 3) as usize],
            ])?;
            info.execute([id])?;
            if id % 4 == 0 {
                keyword.execute([id, 3])?;
            }
        }
        db.execute_batch("COMMIT;")?;
    }
    drop(catalog);
    let session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
    assert_eq!(session.photos().len(), 100_000);
    let rules: Vec<Group> = (0..20)
        .map(|i| match i % 5 {
            0 => rule("rating", ">=", Some(Value::Number(f64::from(i % 6)))),
            1 => rule("keywords", "any", text("japan")),
            2 => rule("filename", "any", text("IMG_00")),
            3 => {
                let mut r = Rule::new("captureTime", "inLast", Some(Value::Number(30.)));
                r.units = Some("days".into());
                Group::new(
                    Combine::Union,
                    vec![
                        Item::Rule(r),
                        Item::Rule(Rule::new("labelColor", "==", Some(Value::Number(1.)))),
                    ],
                )
            }
            _ => rule("lens", "words", text("XF23mm")),
        })
        .collect();
    let smart: Vec<(CollectionId, Result<Group, Unsupported>)> = rules
        .into_iter()
        .enumerate()
        .map(|(i, g)| (CollectionId(i as i64 + 1), Ok(g)))
        .collect();
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let found = evaluate(
            session.catalog(),
            &smart,
            &HashSet::new(),
            &clock(),
            &Synonyms::new(),
            &AtomicBool::new(false),
        )?;
        let took = started.elapsed();
        let total: usize = found
            .values()
            .map(|m| m.as_ref().map_or(0, HashSet::len))
            .sum();
        println!("100k photos, 20 smart collections: {took:?} ({total} memberships)");
    }
    Ok(())
}

#[test]
fn notes_are_searched_except_by_rules_imported_from_lightroom() -> Result<()> {
    let (_dir, mut session, ids) = session()?;
    session.edit_descriptive(
        &[ids[0]],
        DescriptiveEdit::Note("Ask Anna about the print".into()),
    )?;
    let anna = rule("all", "any", text("anna"));
    let (made_here, imported) = (CollectionId(1), CollectionId(2));
    let found = evaluate(
        session.catalog(),
        &[(made_here, Ok(anna.clone())), (imported, Ok(anna))],
        &HashSet::from([imported]),
        &clock(),
        &Synonyms::new(),
        &AtomicBool::new(false),
    )?;
    assert_eq!(
        found[&made_here].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    assert!(found[&imported].as_ref().unwrap().is_empty());
    let noted = rule(crate::collection_rules::NOTE, "notEmpty", None);
    assert_eq!(
        members(&session, &noted, &Synonyms::new())?,
        HashSet::from([ids[0]])
    );
    Ok(())
}

/// Issue #1651: writing ratings through the session must cancel any in-flight
/// smart-collection evaluation before acquiring SQLite's write lock, rather
/// than waiting for the background read to finish and only cancelling on the
/// next frame's `smart_status` poll.
#[test]
fn set_ratings_cancels_in_flight_smart_evaluation_immediately() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    let cancel = session.smart.job.as_ref().unwrap().cancel.clone();
    session.set_ratings(&[(ids[0], 5, 0, String::new())])?;
    assert!(
        cancel.load(Ordering::Relaxed),
        "set_ratings must cancel the running smart-collection job before writing"
    );
    let members = settled(&mut session, &clock());
    assert_eq!(
        members.values().next().unwrap().as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    Ok(())
}

/// Issue #1651: once smart collections have settled for the current day,
/// rating/flag/label updates re-evaluate only the changed photos incrementally
/// and match a fresh full evaluation across every rule kind (keywords with
/// ancestors & synonyms, static collections excluding Quick Collection,
/// folders, descriptive text, Lightroom vs native notes, GPS, photo info,
/// edit facts, virtual copies, and unsupported rules), while non-rating
/// mutations and day changes fall back to full evaluation.
#[test]
fn incremental_rating_updates_match_full_evaluation_across_all_rule_types() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let copy = session.create_virtual_copy(ids[0], None)?.value;
    // Keywords with hierarchy + synonym.
    session.edit_descriptive(
        &[ids[0]],
        DescriptiveEdit::AddKeywords(vec![vec!["Places".into(), "Japan".into()]]),
    )?;
    session.catalog_mut_for_tests().db_for_tests().execute(
        "INSERT INTO keyword_synonyms(keyword, name) SELECT id, 'Nippon' FROM keywords WHERE name='Japan'",
        [],
    )?;
    // Descriptive text, creators, note, GPS.
    session.edit_descriptive(
        &[ids[0]],
        DescriptiveEdit::Text(TextField::Title, "Temple".into()),
    )?;
    session.edit_descriptive(&[ids[0]], DescriptiveEdit::Creators(vec!["Ann Lee".into()]))?;
    session.edit_descriptive(&[ids[0]], DescriptiveEdit::Note("Print soon".into()))?;
    session.catalog_mut_for_tests().db_for_tests().execute(
        "INSERT INTO photo_location(photo, lat, lon) VALUES (?, 35.0, 135.7)",
        [ids[0].0],
    )?;
    // Photo info on master (inherited by virtual copy).
    session.catalog_mut_for_tests().db_for_tests().execute(
        "INSERT INTO photo_info(photo, camera, lens, focal, aperture, exposure, iso, width, height)
         VALUES (?, 'X-T5', 'XF23mm', 23, 2.8, 0.004, 400, 6000, 4000)",
        [ids[0].0],
    )?;
    // Static collection + Quick Collection.
    let quick = session.ensure_quick_collection()?;
    session.change_collection(quick, &[ids[0], ids[1]], &[])?;
    let fav =
        session.create_collection(CollectionKind::Collection, "Favorites", None, &[ids[0]])?;
    assert_ne!(fav, quick);
    // Edit facts on ids[0].
    let photo0 = session
        .photos()
        .iter()
        .find(|p| p.id == ids[0])
        .unwrap()
        .clone();
    let mut recipe = crate::model::recipe::Recipe {
        crop: [0.1, 0.1, 0.9, 0.9],
        ..Default::default()
    };
    recipe.effects.monochrome = true;
    session.save_edit(
        photo0.id,
        &photo0.path,
        &crate::storage::Identity::read(&photo0.path)?,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;

    let combined =
        |a: Rule, b: Rule| Group::new(Combine::Intersect, vec![Item::Rule(a), Item::Rule(b)]);
    let c_kw = add_smart(
        &mut session,
        "Rated Nippon",
        Some(&combined(
            Rule::new("rating", ">=", Some(Value::Number(4.))),
            Rule::new("keywords", "any", text("nippon")),
        )),
    )?;
    let c_coll = add_smart(
        &mut session,
        "Rated Favorites",
        Some(&combined(
            Rule::new("rating", ">=", Some(Value::Number(4.))),
            Rule::new("collection", "any", text("favorites")),
        )),
    )?;
    let c_quick = add_smart(
        &mut session,
        "Quick Ignored",
        Some(&combined(
            Rule::new("rating", ">=", Some(Value::Number(1.))),
            Rule::new("collection", "any", text("quick")),
        )),
    )?;
    let mut recent_edit = Rule::new("touchTime", "inLast", Some(Value::Number(2.)));
    recent_edit.units = Some("days".into());
    let c_meta = add_smart(
        &mut session,
        "Rated Temple Camera Cropped",
        Some(&Group::new(
            Combine::Intersect,
            vec![
                Item::Rule(Rule::new("rating", ">=", Some(Value::Number(4.)))),
                Item::Rule(Rule::new("folder", "words", text("trips"))),
                Item::Rule(Rule::new("title", "words", text("temple"))),
                Item::Rule(Rule::new("creator", "==", text("ann lee"))),
                Item::Rule(Rule::new("hasGPSData", "==", Some(Value::Bool(true)))),
                Item::Rule(Rule::new("camera", "==", text("X-T5"))),
                Item::Rule(Rule::new("cropped", "isTrue", Some(Value::Bool(true)))),
                Item::Rule(Rule::new("treatment", "==", text("grayscale"))),
                Item::Rule(recent_edit),
                Item::Rule(Rule::new("all", "any", text("print"))),
            ],
        )),
    )?;
    // Lightroom-imported rule searching "print" must exclude notes incrementally too.
    let c_lr_note = {
        let catalog = session.catalog_mut_for_tests();
        let id: i64 = catalog.db_for_tests().query_row(
            "INSERT INTO collections(name, parent, kind)
             VALUES ('LR Print', NULL, 'com.adobe.ag.library.smart_collection') RETURNING id",
            [],
            |r| r.get(0),
        )?;
        let id = CollectionId(id);
        let lr = "s = {\n\t{\n\t\tcriteria = \"rating\",\n\t\toperation = \">=\",\n\t\tvalue = 4,\n\t},\n\t{\n\t\tcriteria = \"all\",\n\t\toperation = \"any\",\n\t\tvalue = \"print\",\n\t},\n\tcombine = \"intersect\",\n}\n";
        catalog.set_smart_rules(id, &crate::catalog::SmartRules::from_lightroom(lr))?;
        session.reload()?;
        id
    };
    let c_copy_cam = add_smart(
        &mut session,
        "Picked X-T5",
        Some(&combined(
            Rule::new("pick", "==", Some(Value::Number(1.))),
            Rule::new("camera", "==", text("X-T5")),
        )),
    )?;
    let c_broken = add_smart(&mut session, "Broken", None)?;

    let today = Clock {
        today: crate::platform::clock::clock().today,
        week_start: 0,
    };

    // Initial evaluation must be full.
    let initial = settled(&mut session, &today);
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert!(initial[&c_kw].as_ref().unwrap().is_empty());
    assert!(initial[&c_broken].is_err());

    // Helper comparing settled members against a fresh full evaluation.
    let full_eval = |session: &CatalogSession, clock: &Clock| -> Result<Members> {
        let synonyms = session.catalog().keyword_synonyms()?;
        evaluate(
            session.catalog(),
            &session.smart_rules_listed(),
            &session.smart_rules_from_lightroom(),
            clock,
            &synonyms,
            &AtomicBool::new(false),
        )
    };

    // Rate master & pick copy incrementally.
    session.set_ratings(&[(ids[0], 5, 0, "Red".into())])?;
    assert_eq!(session.smart_status(&today), SmartStatus::Pending);
    assert_eq!(session.smart.last_job_was_incremental, Some(true));
    // Rapid second rating before the first settles coalesces both into incremental evaluation.
    session.set_ratings(&[(copy, 0, 1, String::new())])?;
    let after_rate = settled(&mut session, &today);
    assert_eq!(session.smart.last_job_was_incremental, Some(true));
    assert_eq!(after_rate, full_eval(&session, &today)?);
    assert_eq!(
        after_rate[&c_kw].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    assert_eq!(
        after_rate[&c_coll].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    assert!(after_rate[&c_quick].as_ref().unwrap().is_empty());
    assert_eq!(
        after_rate[&c_meta].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );
    assert!(after_rate[&c_lr_note].as_ref().unwrap().is_empty());
    assert_eq!(
        after_rate[&c_copy_cam].as_ref().unwrap(),
        &HashSet::from([copy])
    );
    assert!(after_rate[&c_broken].is_err());

    // Lowering rating removes photo incrementally.
    session.set_ratings(&[(ids[0], 2, 0, String::new())])?;
    let after_unrate = settled(&mut session, &today);
    assert_eq!(session.smart.last_job_was_incremental, Some(true));
    assert_eq!(after_unrate, full_eval(&session, &today)?);
    assert!(after_unrate[&c_kw].as_ref().unwrap().is_empty());
    assert!(after_unrate[&c_meta].as_ref().unwrap().is_empty());

    // Non-rating mutation invalidates incremental baseline and runs full scan.
    session.edit_descriptive(
        &[ids[1]],
        DescriptiveEdit::Text(TextField::Title, "Fox".into()),
    )?;
    let after_desc = settled(&mut session, &today);
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert_eq!(after_desc, full_eval(&session, &today)?);

    // Day change invalidates incremental baseline and runs full scan.
    let tomorrow = Clock {
        today: Date(today.today.0 + 1),
        ..today
    };
    let after_day = settled(&mut session, &tomorrow);
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert_eq!(after_day, full_eval(&session, &tomorrow)?);
    Ok(())
}

/// Rating more photos than `INCREMENTAL_LIMIT` falls back to a full scan cleanly.
#[test]
fn batch_rating_above_incremental_limit_falls_back_to_full_scan() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("many.rawmakase");
    let catalog = Catalog::create(&path)?;
    {
        let db = catalog.db_for_tests();
        db.execute_batch(
            "BEGIN;
             INSERT INTO roots(id, original_path) VALUES (1, '/photos');
             INSERT INTO folders(id, root, relative_path) VALUES (1, 1, 'trip');",
        )?;
        let mut stmt = db.prepare(
            "INSERT INTO photos(id, folder, filename, original_path, rating) VALUES (?, 1, ?, ?, 0)",
        )?;
        for id in 1..=(INCREMENTAL_LIMIT as i64 + 10) {
            let name = format!("p{id:04}.jpg");
            stmt.execute(rusqlite::params![id, name, format!("/photos/trip/{name}")])?;
        }
        db.execute_batch("COMMIT;")?;
    }
    drop(catalog);
    let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
    let smart = add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    settled(&mut session, &clock());
    assert_eq!(session.smart.last_job_was_incremental, Some(false));

    let updates: Vec<_> = session
        .photos()
        .iter()
        .map(|p| (p.id, 5, 0, String::new()))
        .collect();
    session.set_ratings(&updates)?;
    let members = settled(&mut session, &clock());
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert_eq!(members[&smart].as_ref().unwrap().len(), updates.len());
    Ok(())
}

/// Issue #1651: a failed incremental evaluation clears the baseline and reports
/// `SmartStatus::Failed` until the revision changes again.
#[cfg(unix)]
#[test]
fn failed_incremental_evaluation_clears_baseline_and_reports_error() -> Result<()> {
    let (directory, mut session, ids) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    settled(&mut session, &clock());
    session.set_ratings(&[(ids[0], 5, 0, String::new())])?;
    // Catalog disappears before the incremental worker opens it.
    std::fs::remove_file(directory.path().join("library.rawmakase"))?;
    let started = std::time::Instant::now();
    let error = loop {
        match session.smart_status(&clock()) {
            SmartStatus::Pending => {}
            SmartStatus::Failed(error) => break error.to_string(),
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert!(
        error.starts_with("Smart collections could not be read"),
        "{error}"
    );
    assert!(session.smart.incremental.is_none());
    Ok(())
}

/// Non-rating CatalogSession writes (such as Quick Collection / collection
/// membership edits) must also cancel an in-flight smart-collection scan before
/// acquiring SQLite's write lock.
#[test]
fn change_collection_cancels_in_flight_smart_evaluation_immediately() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let quick = session.ensure_quick_collection()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    let cancel = session.smart.job.as_ref().unwrap().cancel.clone();
    session.change_collection(quick, &[ids[0]], &[])?;
    assert!(
        cancel.load(Ordering::Relaxed),
        "change_collection must cancel any running smart-collection scan before writing"
    );
    let _ = settled(&mut session, &clock());
    Ok(())
}

fn pending_job(
    at: (u64, Clock),
) -> (
    std::sync::mpsc::Sender<Result<Outcome, String>>,
    Arc<CancelSignal>,
    Job,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let signal = Arc::new(CancelSignal::new());
    let cancel = signal.cancelled.clone();
    let job = Job {
        at,
        rx,
        signal: signal.clone(),
        cancel,
    };
    (tx, signal, job)
}

/// Background checksum polling must defer while smart-collection evaluation is
/// running so it never starves smart collections or blocks the UI thread on
/// SQLite's lock, then flush buffered checksums once smart evaluation finishes.
#[test]
fn checksum_polling_defers_while_smart_evaluation_runs_without_starving_it() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    session.wake_with(Arc::new(move || {
        let _ = wake_tx.send(());
    }));
    let smart = add_smart(
        &mut session,
        "All",
        Some(&rule("rating", ">=", Some(Value::Number(0.)))),
    )?;
    let now = clock();
    let (smart_tx, signal, job) = pending_job((session.query_revision(), now));
    session.smart.job = Some(job);

    session.start_checksums(|_| true);
    // Wait until the checksum worker has queued at least one result so the
    // deferral assertion deterministically exercises a non-empty queue.
    wake_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("checksum worker should queue a result and wake");

    assert_eq!(session.smart_status(&now), SmartStatus::Pending);
    let deferred = session.poll_checksums();
    assert!(
        deferred.saved.is_empty(),
        "checksums should defer while smart runs"
    );
    assert!(
        !signal.is_cancelled(),
        "poll_checksums must not cancel an in-flight smart scan"
    );

    // Complete the smart job; the next poll must flush every queued checksum.
    let mut members = Members::new();
    members.insert(smart, Ok(ids.iter().copied().collect()));
    smart_tx.send(Ok(Outcome::Full(members))).unwrap();
    drop(smart_tx);
    match session.smart_status(&now) {
        SmartStatus::Ready(ready) => {
            assert_eq!(ready[&smart].as_ref().unwrap().len(), ids.len());
        }
        other => panic!("expected Ready, got {other:?}"),
    }
    assert!(!session.smart_running());

    let started = std::time::Instant::now();
    let mut checksums_saved = 0usize;
    while checksums_saved < ids.len() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "timed out: checksums_saved={checksums_saved}"
        );
        checksums_saved += session.poll_checksums().saved.len();
        if checksums_saved < ids.len() {
            let _ = wake_rx.recv_timeout(std::time::Duration::from_millis(50));
        }
    }
    Ok(())
}

/// Deleting the last smart collection while a smart job is present must clear
/// `smart_running()` immediately so background checksums/people polling never
/// freeze, while retaining the cancelled job receiver until its worker exits so
/// a quick restore cannot spawn a second concurrent worker.
#[test]
fn removing_last_smart_collection_clears_smart_running_and_unblocks_checksums() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    let smart = add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    let now = clock();
    let (smart_tx, signal, job) = pending_job((session.query_revision(), now));
    session.smart.job = Some(job);
    assert!(session.smart_running());

    let removed = session.remove_collections(&[smart])?;
    assert!(signal.is_cancelled());
    assert!(!session.smart_running());
    assert!(
        session.smart.job.is_some(),
        "cancelled worker stays tracked until its channel disconnects"
    );

    // Checksums are immediately unblocked even while the cancelled worker finishes.
    session.start_checksums(|_| true);
    let started = std::time::Instant::now();
    let mut saved = 0usize;
    while saved < ids.len() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        saved += session.poll_checksums().saved.len();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    // Restoring the deleted smart collection before the cancelled worker exits
    // must wait for it rather than spawning a second concurrent evaluation.
    session.restore_collections(&removed)?;
    assert_eq!(session.smart_status(&now), SmartStatus::Pending);
    assert!(Arc::ptr_eq(
        &session.smart.job.as_ref().unwrap().signal,
        &signal
    ));

    // Once the cancelled worker exits, the slot is reaped and a single fresh
    // evaluation settles cleanly.
    drop(smart_tx);
    let members = settled(&mut session, &now);
    assert!(members[&smart].as_ref().unwrap().is_empty());

    // When no smart collection is restored, `clear_smart` reaps the slot as
    // soon as the cancelled worker exits.
    let (smart_tx2, signal2, job2) = pending_job((session.query_revision(), now));
    session.smart.job = Some(job2);
    session.remove_collections(&[smart])?;
    assert!(signal2.is_cancelled());
    assert!(session.smart.job.is_some());
    drop(smart_tx2);
    session.clear_smart();
    assert!(session.smart.job.is_none());
    Ok(())
}

/// An already-cancelled smart job must not count as running, so background
/// housekeeping (checksums/people) is not deferred across backfill batches that
/// already cancelled the smart scan.
#[test]
fn smart_running_is_false_for_cancelled_job() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    assert!(session.smart_running());
    session.set_ratings(&[(ids[0], 5, 0, String::new())])?;
    assert!(!session.smart_running());
    let _ = settled(&mut session, &clock());
    Ok(())
}

/// Changing `Clock::week_start` on the same calendar day must invalidate any
/// incremental baseline and re-evaluate `thisWeek` rules with a full scan.
#[test]
fn week_start_change_invalidates_incremental_baseline() -> Result<()> {
    let (_d, mut session, ids) = session()?;
    // Sunday Dec 6, 2026: in "thisWeek" on Monday Dec 7 when week starts Sunday (0),
    // but not when week starts Monday (1).
    session.catalog_mut_for_tests().db_for_tests().execute(
        "UPDATE photos SET captured = '2026-12-06T12:00:00' WHERE id = ?",
        [ids[0].0],
    )?;
    session.reload()?;
    let this_week = add_smart(
        &mut session,
        "This Week",
        Some(&rule("captureTime", "thisWeek", None)),
    )?;
    let sunday_start = Clock {
        today: Date::from_ymd(2026, 12, 7),
        week_start: 0,
    };
    let monday_start = Clock {
        today: Date::from_ymd(2026, 12, 7),
        week_start: 1,
    };
    let before = settled(&mut session, &sunday_start);
    assert_eq!(
        before[&this_week].as_ref().unwrap(),
        &HashSet::from([ids[0]])
    );

    // Rate a different photo, then poll under the new week_start: must run a
    // full scan and drop ids[0] from This Week.
    session.set_ratings(&[(ids[1], 5, 0, String::new())])?;
    let after = settled(&mut session, &monday_start);
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert!(after[&this_week].as_ref().unwrap().is_empty());
    Ok(())
}

/// Photos an import adds are matched on their own, as a rating changed is, and
/// no smart collection is worked out again over the whole catalog while one
/// runs: that read would hold up its writes.
#[test]
fn photos_an_import_adds_are_matched_on_their_own() -> Result<()> {
    let (directory, mut session, ids) = session()?;
    let all = add_smart(
        &mut session,
        "All",
        Some(&rule("rating", ">=", Some(Value::Number(0.)))),
    )?;
    settled(&mut session, &clock());
    // As a file operation begins: nothing changed yet, nothing is read.
    session.hold_smart(true);
    session.bump_generation();
    assert!(matches!(
        session.smart_status(&clock()),
        SmartStatus::Ready(_)
    ));
    assert!(session.smart.job.is_none());
    let folder = directory.path().join("trips").join("Nara");
    std::fs::create_dir_all(&folder)?;
    image::RgbImage::new(8, 8).save(folder.join("c.jpg"))?;
    session.catalog_mut_for_tests().add_folder(&folder)?;
    let added: Vec<PhotoId> = (session.catalog().photos()?.iter())
        .map(|p| p.id)
        .filter(|id| !ids.contains(id))
        .collect();
    assert_eq!(added.len(), 1);
    session.add_photos(&added)?;
    let members = settled(&mut session, &clock());
    assert_eq!(session.smart.last_job_was_incremental, Some(true));
    assert_eq!(members[&all].as_ref().unwrap().len(), 3);
    // Read again whole, with nothing to add to: not while it is held.
    session.reload()?;
    for _ in 0..5 {
        assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    }
    assert!(session.smart.job.is_none(), "a full job started");
    session.hold_smart(false);
    let members = settled(&mut session, &clock());
    assert_eq!(session.smart.last_job_was_incremental, Some(false));
    assert_eq!(members[&all].as_ref().unwrap().len(), 3);
    Ok(())
}

/// A job under way is stopped before photos added are read, which it would
/// otherwise hold up.
#[test]
fn adding_photos_stops_the_job_first() -> Result<()> {
    let (_d, mut session, _) = session()?;
    add_smart(
        &mut session,
        "Five",
        Some(&rule("rating", ">=", Some(Value::Number(5.)))),
    )?;
    assert_eq!(session.smart_status(&clock()), SmartStatus::Pending);
    let cancel = session.smart.job.as_ref().unwrap().cancel.clone();
    session.add_photos(&[])?;
    assert!(cancel.load(Ordering::Relaxed));
    Ok(())
}
