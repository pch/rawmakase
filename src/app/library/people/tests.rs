//! Finding people in the Library: grouping and naming at the undo log's boundary,
//! the scan's failure and the views, with synthetic faces drawn into JPEGs (no
//! photo of a person). `RAWMAKASE_UI_SHOTS=<dir>` draws the views to PNGs.
use super::*;
use crate::app::Editor;
use crate::app::testing::*;
use crate::catalog::{FaceScan, FoundFace};
use anyhow::Result;
use eframe::egui;

/// A cartoon face's colours: skin, hair and shirt, one set per person.
const LOOKS: [([u8; 3], [u8; 3], [u8; 3]); 8] = [
    ([236, 196, 164], [60, 40, 30], [70, 110, 170]),
    ([198, 150, 110], [20, 20, 20], [180, 70, 60]),
    ([241, 210, 180], [200, 150, 60], [90, 150, 90]),
    ([150, 100, 70], [30, 25, 20], [230, 180, 60]),
    ([225, 185, 150], [120, 70, 40], [120, 80, 160]),
    ([250, 220, 195], [230, 220, 200], [60, 60, 60]),
    ([180, 130, 95], [80, 50, 30], [200, 120, 150]),
    ([230, 190, 160], [160, 60, 40], [50, 140, 150]),
];

/// An 800 × 600 photo of one synthetic face of `person` at `(x, y)` (fractions of
/// the width and height), `size` across, on a plain backdrop; and the face's box.
fn face_photo(person: usize, x: f32, y: f32, size: f32) -> (image::RgbImage, [f32; 4]) {
    let (w, h) = (800u32, 600u32);
    let (skin, hair, shirt) = LOOKS[person % LOOKS.len()];
    let back = [
        120 + (person * 17 % 80) as u8,
        130 + (person * 29 % 70) as u8,
        140,
    ];
    let (cx, cy) = (x * w as f32, y * h as f32);
    let r = size / 2.;
    let image = image::RgbImage::from_fn(w, h, |px, py| {
        let (dx, dy) = (px as f32 - cx, py as f32 - cy);
        let inside = |ax: f32, ay: f32, rx: f32, ry: f32| {
            ((px as f32 - ax) / rx).powi(2) + ((py as f32 - ay) / ry).powi(2) <= 1.
        };
        let eye = |side: f32| inside(cx + side * r * 0.35, cy - r * 0.1, r * 0.1, r * 0.12);
        let mouth = inside(cx, cy + r * 0.42, r * 0.32, r * 0.1) && dy > r * 0.4;
        let c = if eye(-1.) || eye(1.) {
            [30, 30, 40]
        } else if mouth {
            [170, 60, 70]
        } else if inside(cx, cy, r * 0.8, r) {
            skin
        } else if inside(cx, cy - r * 0.25, r * 0.95, r) && dy < 0. {
            hair
        } else if dy > r * 0.9 && dx.abs() < r * 1.6 {
            shirt
        } else {
            back
        };
        image::Rgb(c)
    });
    let bbox = [
        (cx - r * 0.8) / w as f32,
        (cy - r) / h as f32,
        r * 1.6 / w as f32,
        r * 2. / h as f32,
    ];
    (image, bbox)
}

/// A unit vector for person `person`, a little different for each `n`.
fn vector(person: usize, n: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; 16];
    v[person % 16] = 1.0;
    v[(person + 1 + n) % 16] += 0.05 * (n % 3) as f32;
    rawmakase_faces::embed::normalized(v).unwrap()
}

/// A catalog of `faces` synthetic photos, each with one face of the person
/// `person_of(i)` given, recorded as found, and finding people on.
fn catalog_of_faces(
    count: usize,
    person_of: impl Fn(usize) -> usize,
) -> Result<(tempfile::TempDir, std::path::PathBuf, Vec<PhotoId>)> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    for i in 0..count {
        let person = person_of(i);
        let x = 0.35 + 0.3 * ((i * 7) % 5) as f32 / 5.;
        let (image, _) = face_photo(person, x, 0.45, 220.);
        image.save(photos.join(format!("face-{i:03}.jpg")))?;
    }
    let path = d.path().join("people.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    let mut ids: Vec<(String, PhotoId)> = catalog
        .photos()?
        .into_iter()
        .map(|p| (p.filename, p.id))
        .collect();
    ids.sort();
    let mut scans = Vec::new();
    for (i, (name, id)) in ids.iter().enumerate() {
        let person = person_of(i);
        let x = 0.35 + 0.3 * ((i * 7) % 5) as f32 / 5.;
        let (_, bbox) = face_photo(person, x, 0.45, 220.);
        scans.push(FaceScan {
            photo: *id,
            model: FACES.key(),
            identity: crate::storage::Identity::read(&photos.join(name))?,
            size: (800, 600),
            orientation: 1,
            faces: vec![FoundFace {
                bbox,
                score: 0.95,
                pixels: 176.,
                landmarks: [[bbox[0], bbox[1]]; 5],
                embedding: vector(person, i),
            }],
        });
    }
    catalog.save_face_scans(&scans)?;
    catalog.set_finds_people(true)?;
    Ok((d, path, ids.into_iter().map(|(_, id)| id).collect()))
}

/// Draws frames until grouping has answered and its answer is written.
fn settle_grouping(e: &mut Editor) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let library = e.library.as_mut().unwrap();
        library.poll_people(None, None, false);
        let grouped = library.people.worker.as_ref().is_some_and(|w| !w.busy())
            && library
                .session
                .catalog()
                .faces(&FACES.key())
                .unwrap()
                .iter()
                .any(|f| f.cluster.is_some() || f.state == FaceState::Confirmed);
        if grouped {
            library.poll_people(None, None, false);
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grouping never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn editor_of(path: &std::path::Path, ctx: &egui::Context) -> Result<Editor> {
    let mut e = Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.library = Some(Box::new(crate::app::library::Library::load(
        path,
        ctx.clone(),
    )?));
    e.module = crate::app::Module::Library;
    Ok(e)
}

fn keywords(e: &Editor, id: PhotoId) -> Vec<String> {
    e.library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.keywords.clone())
        .unwrap_or_default()
}

/// Faces of one person grouped, named in the view, and the name taken back with one
/// Undo and given again with Redo, keywords and all.
#[test]
fn naming_a_group_is_one_undo_step() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(8, |i| usize::from(i >= 5))?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.library.as_mut().unwrap();
    let data = library.people_data();
    let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
    assert_eq!(
        tiles.iter().map(|t| t.photos).collect::<Vec<_>>(),
        [5, 3],
        "two groups, the biggest first"
    );
    library.change_people(
        PeopleEdit::Name(tiles[0].faces.clone(), "Ann".into()),
        "Name Ann",
    );
    e.sync_undo();
    assert_eq!(keywords(&e, ids[0]), ["Ann < People"]);
    e.undo();
    assert!(keywords(&e, ids[0]).is_empty());
    assert!(e.library.as_mut().unwrap().people_data().people.is_empty());
    e.redo();
    assert_eq!(keywords(&e, ids[0]), ["Ann < People"]);
    // Grouping again after the name keeps it.
    settle_grouping(&mut e);
    let library = e.library.as_mut().unwrap();
    let data = library.people_data();
    let named = data
        .faces
        .iter()
        .filter(|f| f.state == FaceState::Confirmed)
        .count();
    assert_eq!(named, 5);
    Ok(())
}

/// Models that can't be loaded stop the scan with the reason, and the busy state
/// clears; nothing is scanned again until finding people is turned on again.
#[test]
fn a_scan_whose_models_fail_says_why_and_stops() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(2, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    // The faces recorded are of other files than the ones there: scanned again.
    let library = e.library.as_mut().unwrap();
    library.session.delete_face_data()?;
    library.set_finds_people(true)?;
    let empty = d.path().join("no-models");
    std::fs::create_dir(&empty)?;
    library.poll_people(Some(&empty), None, false);
    assert!(library.people_progress().is_some());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while library.people.scan.is_some() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
        library.poll_people(Some(&empty), None, false);
    }
    assert!(library.people.failure.is_some());
    library.poll_people(Some(&empty), None, false);
    assert!(library.people.scan.is_none(), "stopped after a failure");
    Ok(())
}

/// The People view takes no photo keys: the grid behind it is hidden.
#[test]
fn the_people_view_takes_no_grid_keys() -> Result<()> {
    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    e.library.as_mut().unwrap().open_people();
    let live = e.live_keys(&e.context.clone());
    assert!(!live.has(crate::app::shell::keymap::Context::Grid));
    e.library.as_mut().unwrap().show_grid();
    assert!(!e.library.as_ref().unwrap().people_open());
    Ok(())
}

/// A real scan of the photos `RAWMAKASE_FACE_IMAGES` names, through the Library, with
/// the models in `RAWMAKASE_FACE_MODELS`: how long it takes. Run with `--release
/// --ignored --nocapture`.
#[test]
#[ignore = "needs the face models, an ONNX Runtime and photos; a measurement"]
fn time_a_real_scan() -> Result<()> {
    let models = std::path::PathBuf::from(std::env::var("RAWMAKASE_FACE_MODELS")?);
    let images = std::env::var_os("RAWMAKASE_FACE_IMAGES").expect("RAWMAKASE_FACE_IMAGES");
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let mut n = 0;
    for (i, file) in std::env::split_paths(&images).enumerate() {
        std::fs::copy(
            &file,
            photos.join(format!(
                "{i}-{}",
                file.file_name().unwrap().to_string_lossy()
            )),
        )?;
        n += 1;
    }
    let path = d.path().join("scan.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    catalog.set_finds_people(true)?;
    drop(catalog);
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    let (start, cpu) = (std::time::Instant::now(), scan::tests::cpu_time());
    library.poll_people(Some(&models), None, false);
    while library.people.scan.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(Some(&models), None, false);
    }
    let (took, cpu) = (start.elapsed(), scan::tests::cpu_time() - cpu);
    let (scanned, faces, _) = library.session.catalog().face_counts(&FACES.key())?;
    eprintln!(
        "{scanned} of {n} photos scanned in {took:.2?} ({:.0} ms each, {:.1} photos/s, {} threads): {faces} faces; CPU {:.0} ms a photo, {:.0}% of a core",
        took.as_secs_f64() * 1000. / n.max(1) as f64,
        n as f64 / took.as_secs_f64(),
        scan::threads(),
        cpu.as_secs_f64() * 1000. / n.max(1) as f64,
        100. * cpu.as_secs_f64() / took.as_secs_f64(),
    );
    assert_eq!(scanned, n);
    Ok(())
}

/// An installer whose folder holds files standing in for the face models, as an
/// install leaves them: nothing loads them in a shot.
fn fake_models(dir: &std::path::Path) -> crate::app::develop::model_installer::Installer {
    use rawmakase_model_install::{RECEIPT, receipt};
    let files = rawmakase_faces::manifest::face_files();
    for file in &files {
        std::fs::File::create(dir.join(file.name))
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    std::fs::write(dir.join(RECEIPT), receipt(&files)).unwrap();
    crate::app::develop::model_installer::Installer::new(
        crate::app::develop::model_installer::FACES,
        dir.to_path_buf(),
    )
}

/// Draws `add` over the whole window, as the app draws itself.
fn whole_window(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui)) {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("people-shot"))
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.set_max_size(screen.size());
            add(ui);
        });
}

/// Every face's cut-out, waited for, so a shot shows them.
fn wait_for_crops(library: &mut Library, ctx: &egui::Context) {
    let faces = library.people_data().faces.clone();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while faces.iter().any(|f| library.face_crop(ctx, f).is_none()) {
        assert!(
            std::time::Instant::now() < deadline,
            "the faces were never cut out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// About 30 people, named and not: the overview at a wide window.
fn crowd() -> Result<(tempfile::TempDir, std::path::PathBuf)> {
    // 32 people with 1 to 4 photos each.
    let sizes: Vec<usize> = (0..32).map(|p| 1 + (p * 7) % 4).collect();
    let mut owners = Vec::new();
    for (p, n) in sizes.iter().enumerate() {
        owners.extend(std::iter::repeat_n(p, *n));
    }
    let (d, path, _) = catalog_of_faces(owners.len(), |i| owners[i])?;
    let mut catalog = crate::catalog::Catalog::open(path.as_path())?;
    let faces = catalog.faces(&FACES.key())?;
    // A group per person; a person of one photo is alone, as grouping leaves it.
    let groups: BTreeMap<FaceId, i64> = faces
        .iter()
        .enumerate()
        .filter(|(i, _)| sizes[owners[*i]] > 1)
        .map(|(i, f)| (f.id, owners[i] as i64 + 1))
        .collect();
    let known = faces.iter().map(|f| f.id).collect();
    catalog.save_face_grouping(&FACES.key(), &known, &groups, &BTreeMap::new())?;
    const NAMES: [&str; 18] = [
        "Ada", "Bo", "Carla", "Dev", "Elif", "Finn", "Greta", "Henrik", "Henrik", "Ines", "Jonas",
        "Kai", "Lena", "Mats", "Noor", "Olu", "Pia", "Quinn",
    ];
    for (p, name) in NAMES.iter().enumerate() {
        let mine: Vec<FaceId> = faces
            .iter()
            .enumerate()
            .filter(|(i, _)| owners[*i] == p)
            .map(|(_, f)| f.id)
            .collect();
        if name == &"Henrik" && p == 8 {
            // A second Henrik: another person of the same name, as a Lightroom
            // catalog may bring.
            let keyword = catalog.create_keyword("Henrik ", None)?.0;
            catalog
                .db_for_tests()
                .execute("INSERT INTO people(id, keyword) VALUES (900, ?)", [keyword])?;
            catalog.confirm_faces(&mine, PersonId(900))?;
        } else {
            catalog.name_faces(&mine, name)?;
        }
    }
    Ok((d, path))
}

#[test]
fn shots_of_the_people_view() -> Result<()> {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let (_d, path) = crowd()?;
    let models = tempfile::tempdir()?;
    let open = |e: &mut Editor, ctx: &egui::Context| {
        let mut library = crate::app::library::Library::load(&path, ctx.clone()).unwrap();
        library.open_people();
        // The models stand installed, the scan stopped: nothing runs in a shot.
        library.stop_finding_people();
        e.faces_model = fake_models(models.path());
        wait_for_crops(&mut library, ctx);
        e.library = Some(Box::new(library));
        e.module = crate::app::Module::Library;
    };
    let overview = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        e.panels.library.right = crate::app::shell::panels::Visibility::Hidden;
    };
    crate::app::ui::shots::shot(
        "people-overview",
        egui::vec2(1760., 1100.),
        overview,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let naming = |e: &mut Editor, ctx: &egui::Context| {
        overview(e, ctx);
        let library = e.library.as_mut().unwrap();
        let data = library.people_data();
        let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
        let group = tiles.iter().find_map(|t| t.group).unwrap();
        library.people.view.naming_for_shot(group, "He");
    };
    crate::app::ui::shots::shot(
        "people-naming",
        egui::vec2(1760., 1100.),
        naming,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let person = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        let library = e.library.as_mut().unwrap();
        let ada = library
            .people_data()
            .people
            .iter()
            .find(|p| p.name == "Dev")
            .unwrap()
            .id;
        // Two of Dev's faces suggested, as grouping would suggest them.
        let theirs: Vec<FaceId> = library
            .people_data()
            .faces
            .iter()
            .filter(|f| f.person == Some(ada))
            .map(|f| f.id)
            .collect();
        library.change_people(PeopleEdit::Unname(theirs[1..].to_vec()), "Unname");
        let suggested: BTreeMap<FaceId, PersonId> = theirs[1..].iter().map(|f| (*f, ada)).collect();
        library
            .session
            .save_face_grouping(
                &FACES.key(),
                &theirs.iter().copied().collect(),
                &BTreeMap::new(),
                &suggested,
            )
            .unwrap();
        library.people.data = None;
        library.people.view.person = Some(ada);
        wait_for_crops(library, ctx);
    };
    crate::app::ui::shots::shot(
        "people-person",
        egui::vec2(1400., 800.),
        person,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    // Dev's name clicked on his page: in a field, being typed over.
    let renaming = |e: &mut Editor, ctx: &egui::Context| {
        person(e, ctx);
        let library = e.library.as_mut().unwrap();
        let dev = library.people.view.person.unwrap();
        library.people.view.renaming_for_shot(dev, "Devika");
    };
    crate::app::ui::shots::shot(
        "people-person-renaming",
        egui::vec2(1400., 800.),
        renaming,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let loupe = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        let library = e.library.as_mut().unwrap();
        let first = library.session.photos()[0].id;
        library.people.open = false;
        library.people.show_boxes = true;
        library.select(Some(first));
        library.open_loupe();
    };
    crate::app::ui::shots::shot("people-loupe", egui::vec2(1200., 800.), loupe, |e, ctx| {
        whole_window(ctx, |ui| e.draw(ui));
    });
    Ok(())
}

/// Delete All Face Data can't be undone, nor can the namings before it: the undo log
/// lets go of them.
#[test]
fn deleting_face_data_leaves_nothing_of_people_to_undo() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
    library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
    e.sync_undo();
    assert!(e.can_undo());
    e.delete_face_data()?;
    assert!(
        !e.can_undo(),
        "a naming before the deletion is still in the log"
    );
    e.undo();
    assert_eq!(keywords(&e, ids[0]), ["Ann < People"]);
    Ok(())
}

/// Turned off and on again, finding people scans what it didn't; Stop then on again
/// too. The photos it never got to are not taken for tried.
#[test]
fn turning_finding_people_on_again_resumes() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(2, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    library.session.delete_face_data()?;
    library.set_finds_people(true)?;
    let empty = d.path().join("no-models");
    std::fs::create_dir(&empty)?;
    let run = |library: &mut Library| {
        library.poll_people(Some(&empty), None, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while library.people.scan.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
            library.poll_people(Some(&empty), None, false);
        }
    };
    run(library);
    assert!(library.people.failure.is_some());
    library.set_finds_people(false)?;
    library.set_finds_people(true)?;
    library.poll_people(Some(&empty), None, false);
    assert!(
        library.people_progress().is_some(),
        "on again, it scans again"
    );
    library.stop_finding_people();
    run(library);
    library.set_finds_people(true)?;
    library.poll_people(Some(&empty), None, false);
    assert!(library.people_progress().is_some(), "resumed after Stop");
    Ok(())
}

/// With nothing changed, the photos to scan aren't worked out again every frame.
#[test]
fn the_photos_to_scan_are_read_only_when_something_changed() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    let models = tempfile::tempdir()?;
    library.poll_people(Some(models.path()), None, false);
    let read = library.people.todo_reads;
    for _ in 0..20 {
        library.poll_people(Some(models.path()), None, false);
    }
    assert_eq!(library.people.todo_reads, read);
    // A file operation holds the catalog: a scan under way stops with the reads.
    library.retry_people();
    library.session.delete_face_data()?;
    library.poll_people(Some(models.path()), None, false);
    assert!(library.people.scan.is_some());
    library.suspend_background_reads();
    assert!(library.people.scan.is_none());
    library.poll_people(Some(models.path()), None, false);
    assert!(library.people.scan.is_none(), "held off while suspended");
    Ok(())
}

/// A grouping thread that died is started again, a few times, and finding people
/// isn't said to be at work once it is off.
#[test]
fn a_lost_grouping_thread_is_started_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    library.people.worker = Some(worker::Worker::lost());
    library.poll_people(None, None, false);
    library.poll_people(None, None, false);
    assert!(library.people.worker.as_ref().is_some_and(|w| !w.gone()));
    assert_eq!(library.people.restarts, 1);
    library.set_finds_people(false)?;
    library.poll_people(None, None, false);
    assert!(!library.finding_people());
    Ok(())
}

/// A catalog of 48,000 photos and about 60,000 faces of 3,000 people: how long
/// grouping takes from nothing, how long naming a group takes on the interface's thread
/// and until grouping answered, and what an idle frame costs. Run with `--release
/// --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn time_people_in_a_large_catalog() -> Result<()> {
    use std::time::Instant;
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let n = 48_000;
    for i in 0..n {
        std::fs::write(photos.join(format!("{i:05}.jpg")), b"x")?;
    }
    let path = d.path().join("large.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    let ids: Vec<PhotoId> = catalog.photos()?.iter().map(|p| p.id).collect();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32 * 2. - 1.
    };
    let centres: Vec<Vec<f32>> = (0..3_000)
        .map(|_| rawmakase_faces::embed::normalized((0..128).map(|_| next()).collect()).unwrap())
        .collect();
    let identity = crate::storage::Identity {
        size: 1,
        modified_ns: 1,
        prefix_hash: "0".into(),
    };
    let mut scans = Vec::new();
    let mut face = 0usize;
    for (i, id) in ids.iter().enumerate() {
        let count = 1 + usize::from(i % 4 == 0);
        let faces = (0..count)
            .map(|_| {
                face += 1;
                // Skewed: a fifth of the faces are one person's.
                let person = if face.is_multiple_of(5) {
                    0
                } else {
                    face * 7 % 3_000
                };
                let v: Vec<f32> = centres[person].iter().map(|c| c + 0.03 * next()).collect();
                FoundFace {
                    bbox: [0.4, 0.3, 0.2, 0.25],
                    score: 0.9,
                    pixels: 120.,
                    landmarks: [[0.5, 0.4]; 5],
                    embedding: rawmakase_faces::embed::normalized(v).unwrap(),
                }
            })
            .collect();
        scans.push(FaceScan {
            photo: *id,
            model: FACES.key(),
            identity: identity.clone(),
            size: (800, 600),
            orientation: 1,
            faces,
        });
    }
    for chunk in scans.chunks(1_000) {
        catalog.save_face_scans(chunk)?;
    }
    catalog.set_finds_people(true)?;
    drop(catalog);
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    let start = Instant::now();
    library.poll_people(None, None, false);
    let ui = start.elapsed();
    while library.people.worker.as_ref().is_some_and(|w| w.busy()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, None, false);
    }
    let loaded = start.elapsed();
    let data = library.people_data();
    let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
    let group = tiles
        .iter()
        .max_by_key(|t| t.faces.len())
        .unwrap()
        .faces
        .clone();
    let small = tiles
        .iter()
        .filter(|t| t.group.is_some())
        .nth(10)
        .unwrap()
        .faces
        .clone();
    let start = Instant::now();
    library.change_people(PeopleEdit::Name(group.clone(), "Big".into()), "Name Big");
    let naming_ui = start.elapsed();
    while library.people.worker.as_ref().is_some_and(|w| w.busy()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, None, false);
    }
    let naming = start.elapsed();
    let start = Instant::now();
    library.change_people(
        PeopleEdit::Name(small.clone(), "Small".into()),
        "Name Small",
    );
    let small_ui = start.elapsed();
    while library.people.worker.as_ref().is_some_and(|w| w.busy()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, None, false);
    }
    let small_done = start.elapsed();
    let start = Instant::now();
    for _ in 0..100 {
        library.poll_people(None, None, false);
    }
    let idle = start.elapsed() / 100;
    eprintln!(
        "{n} photos, {face} faces: first poll {ui:.2?}, grouped from nothing in {loaded:.2?}; \
         naming {} faces: {naming_ui:.2?} on the interface's thread, {naming:.2?} until grouped; \
         naming {} faces: {small_ui:.2?}, {small_done:.2?}; an idle frame {idle:.2?}",
        group.len(),
        small.len()
    );
    Ok(())
}

/// While the People view shows, no key acts on the photos the grid behind it would
/// select: ratings, flags, Select All, the arrows, Delete, Auto Settings, Rotate and
/// the Keyword Set keys do nothing.
#[test]
fn keys_dont_reach_the_hidden_grid() -> Result<()> {
    use egui::{Key, Modifiers};
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let library = e.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    library.open_people();
    for (key, modifiers) in [
        (Key::Num5, Modifiers::NONE),
        (Key::P, Modifiers::NONE),
        (Key::Num6, Modifiers::NONE),
        (Key::A, Modifiers::COMMAND),
        (Key::ArrowRight, Modifiers::NONE),
        (Key::Delete, Modifiers::NONE),
        (Key::Backspace, Modifiers::NONE),
        (Key::U, Modifiers::COMMAND | Modifiers::SHIFT),
        (Key::Num1, Modifiers::ALT),
        // Create Virtual Copy and Edit In act on the selection everywhere else.
        (Key::Quote, Modifiers::COMMAND),
        (Key::E, Modifiers::COMMAND),
    ] {
        press(&mut e, key, modifiers);
    }
    let library = e.library.as_ref().unwrap();
    assert!(library.people_open());
    assert_eq!(library.session.photos().len(), 3, "no virtual copy made");
    let a = library.photo(ids[0]).unwrap();
    assert_eq!((a.rating, a.flag, a.label.as_str()), (0, 0, ""));
    assert!(a.keywords.is_empty());
    assert_eq!(library.selected_ids(), vec![ids[0]]);
    assert!(!e.activity.is_busy(), "a batch started");
    Ok(())
}

/// Two files standing in for the user's own models: chosen, but nothing loads them.
fn own_models(dir: &std::path::Path) -> Result<rawmakase_faces::CustomModels> {
    let (detector, embedder) = (dir.join("detector.onnx"), dir.join("embedder.onnx"));
    std::fs::write(&detector, b"not a detector")?;
    std::fs::write(&embedder, b"not an embedder")?;
    Ok(rawmakase_faces::CustomModels {
        detector: rawmakase_faces::CustomFile::read(&detector)?,
        embedder: rawmakase_faces::CustomFile::read(&embedder)?,
    })
}

/// The user's own model files find people in the pack's place: everything is
/// scanned again for them, and their faces are kept and shown apart from the pack's;
/// the pack chosen again shows its own faces again.
#[test]
fn own_model_files_find_people_apart_from_the_packs() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let own = own_models(d.path())?;
    let library = e.library.as_mut().unwrap();
    assert_eq!(library.people_data().faces.len(), 3);
    library.poll_people(None, Some(&own), false);
    assert_eq!(library.face_model(), own.key());
    assert!(
        library.people_data().faces.is_empty(),
        "the pack's faces aren't theirs"
    );
    assert_eq!(
        library.people_progress(),
        Some((0, 3)),
        "every photo is scanned again with them"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while library.people.scan.is_some() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, Some(&own), false);
    }
    assert!(
        library.people_failure().is_some(),
        "files that aren't models say why"
    );
    let catalog = library.session.catalog();
    assert_eq!(
        catalog.face_counts(&own.key())?.0,
        0,
        "nothing recorded for them"
    );
    // The pack again: its faces, and no failure of the others'.
    library.poll_people(None, None, false);
    assert_eq!(library.face_model(), FACES.key());
    assert!(library.people_failure().is_none());
    assert_eq!(library.people_data().faces.len(), 3);
    Ok(())
}

/// The embedder chosen after the detector makes both the models found with; a file
/// that can't be read chooses nothing. The choice is read back from the session.
#[test]
fn choosing_own_model_files_takes_the_detector_then_the_embedder() -> Result<()> {
    use crate::app::shell::dialogs::FaceFile;
    let d = tempfile::tempdir()?;
    let own = own_models(d.path())?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.face_model_chosen(FaceFile::Embedder, Ok(own.embedder.clone()));
    assert!(e.custom_faces.is_none(), "no detector chosen first");
    e.preferences.face_detector = Some(own.detector.clone());
    e.face_model_chosen(FaceFile::Embedder, Err("gone".into()));
    assert!(e.custom_faces.is_none() && e.preferences.face_detector.is_none());
    e.preferences.face_detector = Some(own.detector.clone());
    e.face_model_chosen(FaceFile::Embedder, Ok(own.embedder.clone()));
    assert_eq!(e.custom_faces.as_ref(), Some(&own));
    let saved = crate::app::preferences::session::Session {
        custom_face_models: Some(
            crate::app::preferences::session::CustomFaceModels::from_models(&own),
        ),
        ..Default::default()
    };
    let again = Editor::with_context(&ctx, None, saved, None);
    assert_eq!(again.custom_faces.as_ref(), Some(&own));
    e.use_face_models(None);
    assert!(e.custom_faces.is_none());
    // The embedder's chooser closed without a file: the detector chosen is let go,
    // and nothing still asks for the embedder.
    e.preferences.face_detector = Some(own.detector);
    let _ = e.tx.send(crate::app::worker::Event::DialogClosed);
    e.events(&ctx);
    assert!(e.preferences.face_detector.is_none());
    Ok(())
}

/// Grouping that couldn't read the faces (the catalog busy) reads them again rather
/// than answer with only the faces a later change named: no group is lost.
#[test]
fn grouping_that_could_not_read_the_faces_reads_them_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.library.as_mut().unwrap();
    let grouped = |library: &Library| {
        library
            .session
            .catalog()
            .faces(&FACES.key())
            .unwrap()
            .iter()
            .filter(|f| f.cluster.is_some())
            .count()
    };
    assert_eq!(grouped(library), 6);
    // A first read that fails, then a change of one face asked before it is read
    // again.
    let gone = tempfile::tempdir()?;
    let at = gone.path().join("gone.rawmakase");
    let reader = crate::catalog::Catalog::create(&at)?.face_reader();
    std::fs::remove_file(&at)?;
    let one = library.session.catalog().faces(&FACES.key())?[0].clone();
    // A grouping thread whose first read fails.
    library.people.worker = Some(worker::Worker::start(std::sync::Arc::new(|| {})));
    let worker = library.people.worker.as_mut().unwrap();
    worker.ask(worker::Ask::Load(reader, FACES.key()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Some(answer) = worker.poll() {
            assert!(answer.is_err());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never answered");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    worker.ask(worker::Ask::Changed {
        faces: vec![entry(&one)],
        gone: vec![],
        rejected: vec![],
        unrejected: vec![],
    });
    while library.people.reloads == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the change was answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, None, false);
        assert_eq!(
            grouped(library),
            6,
            "nothing written from a partial grouping"
        );
    }
    assert_eq!(grouped(library), 6, "nothing written from the failed read");
    while library.people.reloads != 0 {
        assert!(std::time::Instant::now() < deadline, "never read again");
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, None, false);
    }
    assert_eq!(grouped(library), 6);
    Ok(())
}

/// A scan whose faces can't be saved isn't started again at once, frame after frame:
/// its photos wait for the next online check, and the failure is said once.
#[test]
fn a_scan_that_cannot_be_saved_waits_and_says_so_once() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.library.as_mut().unwrap();
    library.session.delete_face_data()?;
    library.set_finds_people(true)?;
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    let photo = library.session.photos()[0].path.clone();
    let unsavable = || FaceScan {
        photo: ids[0],
        model: FACES.key(),
        identity: crate::storage::Identity::read(&photo).unwrap(),
        size: (800, 600),
        orientation: 1,
        // A box no column takes.
        faces: vec![FoundFace {
            bbox: [f32::NAN, 0.1, 0.2, 0.2],
            score: 0.9,
            pixels: 100.,
            landmarks: [[0.; 2]; 5],
            embedding: vec![1., 0.],
        }],
    };
    for _ in 0..3 {
        let generation = library.session.generation();
        library.people.scan = Some(scan::Scan::finished(
            vec![scan::Read::Scanned(vec![unsavable()])],
            generation,
        ));
        library.poll_people(Some(&models), None, false);
        library.poll_people(Some(&models), None, false);
        assert!(library.people.scan.is_none(), "started again at once");
    }
    assert!(
        library.people.save_failing,
        "said, once, until a save succeeds"
    );
    // The next online check tries it again.
    library.retry_people();
    library.poll_people(Some(&models), None, false);
    assert!(library.people.scan.is_some());
    Ok(())
}

/// Grouping that gave up reading the faces reads them again later, and groups.
#[test]
fn grouping_that_gave_up_reads_again_later() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.library.as_mut().unwrap();
    // Given up: as after a few failed reads, and the wait over.
    library.people.reloads = RELOADS + 1;
    library.people.rounds = 1;
    library.people.read_again_at = Some(std::time::Instant::now());
    library.poll_people(None, None, false);
    assert!(library.people.read_again_at.is_none());
    assert_eq!(library.people.reloads, 0);
    assert!(
        library
            .people
            .worker
            .as_ref()
            .is_some_and(worker::Worker::busy),
        "reading again"
    );
    settle_grouping(&mut e);
    assert_eq!(e.library.as_ref().unwrap().people.rounds, 0);
    Ok(())
}

/// One frame of the whole window given `events`, and its accessibility tree.
fn window(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1400., 900.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

/// Clicks the node labelled `label`; the tree after.
fn click_on(e: &mut Editor, label: &str) -> egui::accesskit::TreeUpdate {
    let tree = window(e, vec![]);
    let node = labelled(&tree, label)
        .unwrap_or_else(|| panic!("no {label:?}"))
        .clone();
    let [down, up] = press_and_release(centre(&node));
    window(e, down);
    window(e, up);
    window(e, vec![])
}

fn typed(text: &str, key: egui::Key) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::Text(text.into())];
    events.extend(key_down(key, egui::Modifiers::NONE));
    events
}

/// The People overview with two unnamed groups, drawn, its tiles' faces cut out.
fn overview_of_groups() -> Result<(tempfile::TempDir, Editor, egui::Context)> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let (d, path, _) = catalog_of_faces(8, |i| usize::from(i >= 5))?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    e.library.as_mut().unwrap().open_people();
    window(&mut e, vec![]);
    Ok((d, e, ctx))
}

/// Clicking an unnamed group's tile puts a name field there at once, focused and
/// empty: Enter names the group, Escape leaves it unnamed.
#[test]
fn clicking_a_group_names_it_there() -> Result<()> {
    let (_d, mut e, ctx) = overview_of_groups()?;
    click_on(&mut e, "Unnamed group, 5 Photos");
    let focused = ctx.memory(|m| m.focused());
    assert!(focused.is_some(), "a field has the focus");
    let library = e.library.as_ref().unwrap();
    assert!(library.people.view.naming_text().is_some_and(str::is_empty));
    // Escape: nothing named, no field.
    window(&mut e, key_down(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    let library = e.library.as_mut().unwrap();
    assert!(library.people.view.naming_text().is_none());
    assert!(library.people_data().people.is_empty());
    // Again, and a name typed with Enter.
    click_on(&mut e, "Unnamed group, 5 Photos");
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    let library = e.library.as_mut().unwrap();
    let people = &library.people_data().people;
    assert_eq!(
        people
            .iter()
            .map(|p| (p.name.as_str(), p.photos))
            .collect::<Vec<_>>(),
        [("Ann", 5)]
    );
    Ok(())
}

/// A named person's tile opens their page, whose name is edited where it is: a click
/// on it puts it in a field, Enter renames them (one step for Undo), Escape doesn't.
#[test]
fn a_persons_name_is_edited_on_their_page() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    click_on(&mut e, "Unnamed group, 5 Photos");
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    click_on(&mut e, "Ann, 5 Photos");
    let library = e.library.as_ref().unwrap();
    assert!(library.people.view.person.is_some(), "her page");
    click_on(&mut e, "Ann");
    assert!(
        e.library.as_ref().unwrap().people.view.renaming_text() == Some("Ann"),
        "her name in a field"
    );
    // Escape keeps the name.
    window(&mut e, key_down(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        e.library
            .as_ref()
            .unwrap()
            .people
            .view
            .renaming_text()
            .is_none()
    );
    click_on(&mut e, "Ann");
    // The name is selected: what is typed takes its place.
    window(&mut e, typed("Anna", egui::Key::Enter));
    window(&mut e, vec![]);
    e.sync_undo();
    let names = |e: &mut Editor| -> Vec<String> {
        e.library
            .as_mut()
            .unwrap()
            .people_data()
            .people
            .iter()
            .map(|p| p.name.clone())
            .collect()
    };
    assert_eq!(names(&mut e), ["Anna"]);
    e.undo();
    assert_eq!(names(&mut e), ["Ann"]);
    Ok(())
}

/// With a tile's focus, Enter starts naming it.
#[test]
fn enter_on_a_focused_tile_names_it() -> Result<()> {
    let (_d, mut e, ctx) = overview_of_groups()?;
    let library = e.library.as_mut().unwrap();
    let data = library.people_data();
    let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
    let group = tiles[1].group.expect("a group");
    // Focus the tile, as Tab would.
    ctx.memory_mut(|m| m.request_focus(view::tile_id(None, Some(group))));
    window(&mut e, vec![]);
    window(&mut e, key_down(egui::Key::Enter, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        e.library
            .as_ref()
            .unwrap()
            .people
            .view
            .naming_text()
            .is_some()
    );
    assert!(
        ctx.memory(|m| m.focused())
            .is_some_and(|f| f != view::tile_id(None, Some(group)))
    );
    Ok(())
}

/// A group dragged onto a person is theirs; its face follows the pointer meanwhile.
#[test]
fn a_group_dropped_on_a_person_is_theirs() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    click_on(&mut e, "Unnamed group, 5 Photos");
    window(&mut e, typed("Ann", egui::Key::Enter));
    let tree = window(&mut e, vec![]);
    let from = centre(labelled(&tree, "Unnamed group, 3 Photos").expect("group"));
    let to = centre(labelled(&tree, "Ann, 5 Photos").expect("Ann"));
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    window(
        &mut e,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    for step in 1..=10 {
        let at = from + (to - from) * (step as f32 / 10.);
        window(&mut e, vec![egui::Event::PointerMoved(at)]);
    }
    // While dragged, the face follows the pointer, as a hand holding it.
    let floating = egui::LayerId::new(egui::Order::Tooltip, view::dragging_id());
    let ctx = e.context.clone();
    assert!(
        ctx.memory(|m| m.areas().visible_last_frame(&floating)),
        "a face follows"
    );
    window(&mut e, vec![button(to, false)]);
    window(&mut e, vec![]);
    assert!(
        !ctx.memory(|m| m.areas().visible_last_frame(&floating)),
        "and goes"
    );
    let library = e.library.as_mut().unwrap();
    let people = &library.people_data().people;
    assert_eq!(
        people
            .iter()
            .map(|p| (p.name.as_str(), p.photos))
            .collect::<Vec<_>>(),
        [("Ann", 8)]
    );
    Ok(())
}
