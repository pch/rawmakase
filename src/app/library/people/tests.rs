//! Finding people in the Library: grouping and naming at the undo log's boundary,
//! the scan's failure and the views, with synthetic faces drawn into JPEGs (no
//! photo of a person). `RAWMAKASE_UI_SHOTS=<dir>` draws the views to PNGs.
use super::*;
use crate::app::Editor;
use crate::app::library::Library;
use crate::app::testing::*;
use crate::catalog::{FaceId, FaceScan, FaceState, FoundFace, PersonId, PhotoId};
use crate::catalog_session::PeopleEdit;
use anyhow::Result;
use eframe::egui;
use rawmakase_faces::FACES;
use std::collections::BTreeMap;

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
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox,
                score: 0.95,
                pixels: 176.,
                landmarks: [[bbox[0], bbox[1]]; 5],
                embedding: vector(person, i),
            }],
        });
    }
    catalog.set_finds_people(true)?;
    catalog.save_face_scans(&scans)?;
    Ok((d, path, ids.into_iter().map(|(_, id)| id).collect()))
}

/// Draws frames until grouping has answered everything asked of it, and its answers
/// are written.
fn grouping_idle(e: &mut Editor) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let library = e.core.library.as_mut().unwrap();
        library.poll_people(None, false, false);
        if library
            .people
            .grouping_busy_for_tests()
            .is_none_or(|busy| !busy)
        {
            library.poll_people(None, false, false);
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grouping never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Draws frames until grouping has answered and its answer is written.
fn settle_grouping(e: &mut Editor) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let library = e.core.library.as_mut().unwrap();
        library.poll_people(None, false, false);
        let grouped = library.people.grouping_busy_for_tests() == Some(false)
            && library
                .session
                .catalog()
                .faces(&FACES.key())
                .unwrap()
                .iter()
                .any(|f| f.cluster.is_some() || f.state == FaceState::Confirmed);
        if grouped {
            library.poll_people(None, false, false);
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
    e.set_library(crate::app::library::Library::load(path, ctx.clone())?);
    e.core.module = crate::app::Module::Library;
    Ok(e)
}

fn keywords(e: &Editor, id: PhotoId) -> Vec<String> {
    e.core
        .library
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
    let library = e.core.library.as_mut().unwrap();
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
    assert!(
        e.core
            .library
            .as_mut()
            .unwrap()
            .people_data()
            .people
            .is_empty()
    );
    e.redo();
    assert_eq!(keywords(&e, ids[0]), ["Ann < People"]);
    // Grouping again after the name keeps it.
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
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
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let empty = d.path().join("no-models");
    std::fs::create_dir(&empty)?;
    library.poll_people(models_in(&empty), false, false);
    assert!(library.people_progress().is_some());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while library.people.scanning_for_tests() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
        library.poll_people(models_in(&empty), false, false);
    }
    assert!(library.people.failed_for_tests());
    library.poll_people(models_in(&empty), false, false);
    assert!(
        !library.people.scanning_for_tests(),
        "stopped after a failure"
    );
    Ok(())
}

/// The People view takes no photo keys: the grid behind it is hidden.
#[test]
fn the_people_view_takes_no_grid_keys() -> Result<()> {
    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    e.library_host().unwrap().open_people();
    let live = e.live_keys(&e.context.clone());
    assert!(!live.has(crate::app::shell::keymap::Context::Grid));
    e.library_host().unwrap().show_grid();
    assert!(!e.core.library.as_ref().unwrap().people_open());
    Ok(())
}

/// The face models in folder `dir`, with no ONNX Runtime to load them on.
fn models_in(dir: &std::path::Path) -> Option<FaceModels<'_>> {
    Some(FaceModels { dir, runtime: &[] })
}

/// An installer whose folder holds files standing in for the face models, as an
/// install leaves them: nothing loads them in a shot.
fn fake_models(dir: &std::path::Path) -> crate::app::develop::model_installer::Installer {
    use rawmakase_pack::{RECEIPT, receipt};
    let files = rawmakase_faces::pack::files();
    for file in &files {
        std::fs::File::create(dir.join(file.name))
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    std::fs::write(dir.join(RECEIPT), receipt(&files)).unwrap();
    crate::app::develop::model_installer::Installer::faces(dir.to_path_buf())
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
fn wait_for_crops<C, U>(library: &mut LibraryHost<C, U>, ctx: &egui::Context)
where
    C: std::ops::DerefMut<Target = LibraryCore>,
    U: std::ops::DerefMut<Target = LibraryUi>,
{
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
        e.core.faces_model = fake_models(models.path());
        wait_for_crops(&mut library, ctx);
        e.set_library(library);
        e.core.module = crate::app::Module::Library;
    };
    let overview = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        e.core.panels.library.right = crate::session::Visibility::Hidden;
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
        let library = e.core.library.as_mut().unwrap();
        let data = library.people_data();
        let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
        let group = tiles.iter().find_map(|t| t.group).unwrap();
        e.library_ui
            .as_mut()
            .unwrap()
            .people
            .view
            .naming_for_shot(group, "He");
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
        let library = e.core.library.as_mut().unwrap();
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
            .catalog_mut_for_tests()
            .save_face_grouping(
                &FACES.key(),
                &theirs.iter().copied().collect(),
                &BTreeMap::new(),
                &suggested,
            )
            .unwrap();
        library.people.forget_data_for_tests();
        let mut library = e.library_host().unwrap();
        library.ui.people.view.person = Some(ada);
        wait_for_crops(&mut library, ctx);
    };
    crate::app::ui::shots::shot(
        "people-person",
        egui::vec2(1400., 800.),
        person,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    // Two of the faces suggested for Dev chosen, to confirm or take back together.
    let choosing = |e: &mut Editor, ctx: &egui::Context| {
        person(e, ctx);
        let library = e.core.library.as_mut().unwrap();
        let dev = e.library_ui.as_mut().unwrap().people.view.person.unwrap();
        let suggested: Vec<FaceId> = library
            .people_data()
            .faces
            .iter()
            .filter(|f| f.person == Some(dev) && f.state == FaceState::Suggested)
            .map(|f| f.id)
            .take(2)
            .collect();
        e.library_ui
            .as_mut()
            .unwrap()
            .people
            .view
            .choose_faces_for_shot(true, &suggested);
    };
    crate::app::ui::shots::shot(
        "people-person-chosen",
        egui::vec2(1400., 800.),
        choosing,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    // Three unnamed groups chosen in the overview, being named together.
    let groups = |e: &mut Editor, ctx: &egui::Context| {
        overview(e, ctx);
        let library = e.core.library.as_mut().unwrap();
        let data = library.people_data();
        let ids: Vec<i64> = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "")
            .iter()
            .filter_map(|t| t.group)
            .take(3)
            .collect();
        e.library_ui
            .as_mut()
            .unwrap()
            .people
            .view
            .choose_groups_for_shot(&ids, "Gr");
    };
    crate::app::ui::shots::shot(
        "people-groups-chosen",
        egui::vec2(1760., 1100.),
        groups,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    // Dev's name clicked on his page: in a field, being typed over.
    let renaming = |e: &mut Editor, ctx: &egui::Context| {
        person(e, ctx);
        let view = &mut e.library_ui.as_mut().unwrap().people.view;
        let dev = view.person.unwrap();
        view.renaming_for_shot(dev, "Devika");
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
        let mut library = e.library_host().unwrap();
        let first = library.session.photos()[0].id;
        library.view = crate::app::library::core::View::Grid;
        library.ui.people.show_boxes = true;
        library.select(Some(first));
        library.open_loupe();
    };
    crate::app::ui::shots::shot("people-loupe", egui::vec2(1200., 800.), loupe, |e, ctx| {
        whole_window(ctx, |ui| e.draw(ui));
    });
    Ok(())
}

/// Naming people after an import: the Library's offer over the grid, the People view
/// with the import's faces alone (the overview and a person's page), and the setting
/// in Preferences.
#[test]
fn shots_of_naming_people_after_an_import() -> Result<()> {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let (_d, path) = crowd()?;
    let models = tempfile::tempdir()?;
    // Ada's, Bo's and Carla's photos and two unnamed groups' were imported last.
    let imported = |library: &mut LibraryCore| -> Vec<PhotoId> {
        let data = library.people_data();
        let named: Vec<PersonId> = data
            .people
            .iter()
            .filter(|p| ["Ada", "Bo", "Carla"].contains(&p.name.as_str()))
            .map(|p| p.id)
            .collect();
        let groups: std::collections::BTreeSet<i64> = data
            .faces
            .iter()
            .filter(|f| f.state != FaceState::Confirmed)
            .filter_map(|f| f.cluster)
            .take(2)
            .collect();
        data.faces
            .iter()
            .filter(|f| {
                f.person.is_some_and(|p| named.contains(&p))
                    || f.cluster.is_some_and(|g| groups.contains(&g))
                        && f.state != FaceState::Confirmed
            })
            .map(|f| f.photo)
            .collect()
    };
    let open = |e: &mut Editor, ctx: &egui::Context| {
        let mut library = crate::app::library::Library::load(&path, ctx.clone()).unwrap();
        library.stop_finding_people();
        e.core.faces_model = fake_models(models.path());
        wait_for_crops(&mut library, ctx);
        e.set_library(library);
        e.core.module = crate::app::Module::Library;
        e.core.panels.library.right = crate::session::Visibility::Hidden;
        let library = e.core.library.as_mut().unwrap();
        library.set_names_people_after_import(true).unwrap();
        let photos = imported(library);
        let with_faces = photos.len();
        library.offer_people_for_tests(&photos, with_faces);
    };
    crate::app::ui::shots::shot(
        "people-import-offer",
        egui::vec2(1400., 800.),
        open,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let overview = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        let mut library = e.library_host().unwrap();
        library.name_imported_people();
        wait_for_crops(&mut library, ctx);
    };
    crate::app::ui::shots::shot(
        "people-import-overview",
        egui::vec2(1400., 800.),
        overview,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let person = |e: &mut Editor, ctx: &egui::Context| {
        overview(e, ctx);
        let library = e.core.library.as_mut().unwrap();
        let carla = library
            .people_data()
            .people
            .iter()
            .find(|p| p.name == "Carla")
            .unwrap()
            .id;
        e.library_ui.as_mut().unwrap().people.view.person = Some(carla);
    };
    crate::app::ui::shots::shot(
        "people-import-person",
        egui::vec2(1400., 800.),
        person,
        |e, ctx| {
            whole_window(ctx, |ui| e.draw(ui));
        },
    );
    let preferences = |e: &mut Editor, ctx: &egui::Context| {
        open(e, ctx);
        e.onboarding.visible = false;
        e.open_preferences(crate::app::preferences::Tab::Catalog);
        // Scrolled down to the People group.
        e.preferences.scroll_for_tests = Some(1800.);
    };
    crate::app::ui::shots::shot(
        "people-import-preferences",
        egui::vec2(1100., 900.),
        preferences,
        |e, ctx| e.preferences_window(ctx),
    );
    Ok(())
}

/// A naming saved while the catalog's keyword lists can't be read again is still a
/// step for Undo: only listing the photos again failed.
#[test]
fn a_naming_saved_but_not_listed_again_can_be_undone() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
    // A keyword of the photo whose export settings can't be read when it is listed.
    let catalog = library.session.catalog_mut_for_tests();
    catalog.add_keywords(&ids[..1], &[vec!["Trip".into()]])?;
    let broken = "INSERT INTO keyword_export(keyword, include, parents)
                  SELECT id, 'x', 'x' FROM keywords WHERE name = 'Trip'";
    catalog.db_for_tests().execute_batch(broken)?;
    library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
    let catalog = library.session.catalog_mut_for_tests();
    catalog
        .db_for_tests()
        .execute_batch("DELETE FROM keyword_export")?;
    e.sync_undo();
    assert!(e.can_undo(), "the naming is not in the log");
    e.undo();
    assert_eq!(keywords(&e, ids[0]), ["Trip"]);
    Ok(())
}

/// The Loupe's own view places faces only over an unedited photo: an edited one shown
/// there is its stored preview, which its crop may cut to a frame of the same shape
/// as the file's.
#[test]
fn the_loupe_places_faces_only_over_an_unedited_photo() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let mut library = e.library_host().unwrap();
    assert!(library.loupe_places_faces(ids[0]));
    library.session.photos_mut_for_tests()[0].orientation = crate::lr_develop::orientation("CD");
    assert!(!library.loupe_places_faces(ids[0]));
    library.session.photos_mut_for_tests()[0].orientation = None;
    library
        .session
        .catalog()
        .db_for_tests()
        .execute("UPDATE photos SET recipe='{}' WHERE id=?", [ids[0].0])?;
    assert!(!library.loupe_places_faces(ids[0]));
    Ok(())
}

/// The face models' download finishing says finding people starts only when it is on:
/// turned off meanwhile, the download is kept and nothing starts.
#[test]
fn the_models_installed_say_finding_people_starts_only_when_on() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    e.core.library.as_mut().unwrap().set_finds_people(false)?;
    e.core
        .tx
        .send(crate::app::worker::Event::FaceModelInstalled(Ok(())))
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.core.messages.line(), "Face models installed");
    e.core.library.as_mut().unwrap().set_finds_people(true)?;
    e.core
        .tx
        .send(crate::app::worker::Event::FaceModelInstalled(Ok(())))
        .unwrap();
    e.events(&ctx);
    assert_eq!(
        e.core.messages.line(),
        "Face models installed: finding people starts"
    );
    Ok(())
}

/// Another window deleting all face data (or turning finding people off) stops this
/// window's scan at its next save: nothing is kept, the scan ends, and the setting
/// is read again, so this window shows finding people off. Grouping lets go of the
/// faces deleted and stops: turned on again here, a new grouping groups the faces
/// found anew among themselves alone.
#[test]
fn a_scan_stops_when_another_window_turns_finding_people_off() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert!(library.finds_people());
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    let found = |library: &LibraryCore, photo: PhotoId, n: usize| -> Result<FaceScan> {
        let path = library.photo(photo).expect("a photo").path.clone();
        Ok(FaceScan {
            photo,
            model: FACES.key(),
            identity: crate::storage::Identity::read(&path)?,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: [0.1, 0.1, 0.2, 0.2],
                score: 0.9,
                pixels: 176.,
                landmarks: [[0.1, 0.1]; 5],
                embedding: vector(0, n),
            }],
        })
    };
    let feed = |library: &mut LibraryCore, scans: Vec<FaceScan>| {
        let generation = library.session.generation();
        library.people.scan_found_for_tests(scans, generation);
        library.poll_people(models_in(&models), false, false);
    };
    // The other window, on the same file.
    crate::catalog::Catalog::open(path.as_path())?.delete_face_data()?;
    let late = found(library, ids[0], 9)?;
    feed(library, vec![late]);
    assert!(library.session.catalog().faces(&FACES.key())?.is_empty());
    assert!(!library.people.scanning_for_tests());
    assert!(!library.finds_people(), "this window still has it on");
    // As after Delete All Face Data here: grouping doesn't read the faces again
    // while finding people is off.
    assert!(
        library.people.grouping_busy_for_tests().is_none(),
        "grouping kept while off"
    );
    library.poll_people(models_in(&models), false, false);
    assert!(!library.people.scanning_for_tests(), "scanning again");
    // On again here: two faces of the person whose four were deleted. Too few for
    // a group of their own, they are in none: the deleted ones don't count.
    library.set_finds_people(true)?;
    let anew = vec![found(library, ids[0], 10)?, found(library, ids[1], 11)?];
    feed(library, anew);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while library.people.grouping_busy_for_tests() == Some(true) {
        assert!(
            std::time::Instant::now() < deadline,
            "grouping never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        library.poll_people(models_in(&models), false, false);
    }
    library.poll_people(models_in(&models), false, false);
    let faces = library.session.catalog().faces(&FACES.key())?;
    assert_eq!(faces.len(), 2);
    assert!(
        faces
            .iter()
            .all(|f| f.cluster.is_none() && f.person.is_none()),
        "grouped with the deleted faces: {faces:?}"
    );
    Ok(())
}

/// Read Metadata from Files may replace the names face regions suggest: what the
/// Loupe and the People view show is read again after it.
#[test]
fn reading_metadata_from_files_reads_the_faces_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.people_data();
    library.read_metadata_from_files(&ids, Default::default(), Default::default())?;
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread_for_tests();
    }
    assert!(
        !library.people.data_read_for_tests(),
        "the faces are not read again"
    );
    Ok(())
}

/// Read Metadata from Files still reading when all face data is deleted in another
/// window writes what the files say but their face regions, which would bring back
/// the names deleted.
#[test]
fn a_reread_while_face_data_is_deleted_elsewhere_brings_back_no_regions() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(1, |_| 0)?;
    std::fs::write(
        d.path().join("photos").join("face-000.jpg.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#">
 <dc:subject><rdf:Bag><rdf:li>Trip</rdf:li></rdf:Bag></dc:subject>
 <mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name>Ann</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>
</rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.read_metadata_from_files(&ids, Default::default(), Default::default())?;
    crate::catalog::Catalog::open(&path)?.delete_face_data()?;
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread_for_tests();
    }
    assert_eq!(keywords(&e, ids[0]), ["Trip"]);
    let library = e.core.library.as_ref().unwrap();
    assert!(library.session.catalog().faces("mwg-rs")?.is_empty());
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
    let library = e.core.library.as_mut().unwrap();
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

/// A People step taken before all face data was deleted in another window can never be
/// undone: Undo says so and lets go of it, in the window's Undo and the headless one
/// alike, and the next Undo takes back the step before it.
#[test]
fn a_people_step_from_before_face_data_was_deleted_elsewhere_is_let_go_of() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    for headless in [false, true] {
        let ctx = egui::Context::default();
        let (_d, path, ids) = catalog_of_faces(4, |_| 0)?;
        let mut e = editor_of(&path, &ctx)?;
        settle_grouping(&mut e);
        let library = e.core.library.as_mut().unwrap();
        library.edit_metadata(ids[0], Edit::Rating(3), false)?;
        let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
        library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
        e.sync_undo();
        assert_eq!(e.core.undo_log.len(), (2, 0));
        crate::catalog::Catalog::open(&path)?.delete_face_data()?;
        let undo = |e: &mut Editor| match headless {
            true => {
                e.core.step_undo_core(false);
            }
            false => e.undo(),
        };
        undo(&mut e);
        assert_eq!(e.core.undo_log.len(), (1, 0), "headless: {headless}");
        assert!(
            e.core
                .messages
                .line()
                .contains("all face data was deleted since"),
            "{}",
            e.core.messages.line()
        );
        let rating = |e: &Editor| {
            e.core
                .library
                .as_ref()
                .unwrap()
                .photo(ids[0])
                .unwrap()
                .rating
        };
        assert_eq!(rating(&e), 3);
        undo(&mut e);
        assert_eq!(rating(&e), 0, "headless: {headless}");
        assert_eq!(e.core.undo_log.len(), (0, 1));
    }
    Ok(())
}

/// The same for Redo: a People step from before all face data was deleted elsewhere
/// is let go of, and the next Redo makes the step after it again.
#[test]
fn a_people_redo_from_before_face_data_was_deleted_elsewhere_is_let_go_of() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    for headless in [false, true] {
        let ctx = egui::Context::default();
        let (_d, path, ids) = catalog_of_faces(4, |_| 0)?;
        let mut e = editor_of(&path, &ctx)?;
        settle_grouping(&mut e);
        let library = e.core.library.as_mut().unwrap();
        let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
        library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
        e.sync_undo();
        let library = e.core.library.as_mut().unwrap();
        library.edit_metadata(ids[0], Edit::Rating(3), false)?;
        e.sync_undo();
        e.undo();
        e.undo();
        assert_eq!(e.core.undo_log.len(), (0, 2));
        crate::catalog::Catalog::open(&path)?.delete_face_data()?;
        let redo = |e: &mut Editor| match headless {
            true => {
                e.core.step_undo_core(true);
            }
            false => e.redo(),
        };
        redo(&mut e);
        assert_eq!(e.core.undo_log.len(), (0, 1), "headless: {headless}");
        assert!(
            e.core
                .messages
                .line()
                .contains("all face data was deleted since"),
            "{}",
            e.core.messages.line()
        );
        redo(&mut e);
        let rating = e
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(ids[0])
            .unwrap()
            .rating;
        assert_eq!(rating, 3, "headless: {headless}");
        assert_eq!(e.core.undo_log.len(), (1, 0));
    }
    Ok(())
}

/// The faces of an import are offered for naming once none of its photos is left to
/// scan and grouping has answered, with how many of its photos have faces; only
/// while naming after an import is on. Name People… shows the import's people and
/// groups alone, until Show Everyone.
#[test]
fn an_imports_faces_are_offered_once_found() -> Result<()> {
    let ctx = egui::Context::default();
    // Photos 0 to 2 of one person, 3 to 5 of another.
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    // Off: nothing is offered.
    library.people_imported(&ids[..2]);
    assert_eq!(library.people_offer_photos(), None);
    library.set_names_people_after_import(true)?;
    // Photo 1 not scanned yet: the offer waits for it.
    let db = library.session.catalog_mut_for_tests().db_for_tests();
    db.execute(
        "CREATE TEMP TABLE kept AS SELECT * FROM face_scans WHERE photo=?",
        [ids[1].0],
    )?;
    db.execute("DELETE FROM face_scans WHERE photo=?", [ids[1].0])?;
    library.resume_finding_people();
    library.people_imported(&ids[..2]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), None);
    assert!(library.people_offer_photos().is_some());
    // Scanned: offered, with both photos having faces.
    let db = library.session.catalog_mut_for_tests().db_for_tests();
    db.execute_batch("INSERT INTO face_scans SELECT * FROM kept")?;
    library.resume_finding_people();
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), Some(2));

    // Name People…: the first person's group alone, the import being theirs.
    let mut host = e.library_host().unwrap();
    host.name_imported_people();
    assert!(host.people_open());
    assert_eq!(host.people_offer_photos(), None);
    let shown = host.overview_groups_for_tests();
    let all: std::collections::BTreeSet<i64> = host
        .people_data()
        .faces
        .iter()
        .filter_map(|f| f.cluster)
        .collect();
    assert_eq!(all.len(), 2, "two groups in the catalog");
    assert_eq!(shown.len(), 1, "one in the import: {shown:?}");
    host.ui.people.view.show_everyone();
    assert_eq!(host.overview_groups_for_tests().len(), 2);

    // Not Now, or turning it off, ends an offer.
    let library = e.core.library.as_mut().unwrap();
    library.people_imported(&ids[..2]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), Some(2));
    library.set_names_people_after_import(false)?;
    assert_eq!(library.people_offer(), None);
    Ok(())
}

/// An offer waits while the catalog can't say which of the import's photos are
/// scanned, rather than take that for none left to scan.
#[test]
fn an_offer_waits_while_the_photos_to_scan_cant_be_read() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute("DELETE FROM face_scans WHERE photo=?", [ids[1].0])?;
    library.resume_finding_people();
    library.people_imported(&ids[..2]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), None);
    library.people.fail_scan_reads = true;
    library.resume_finding_people();
    library.poll_people(None, false, false);
    assert_eq!(library.people_offer(), None, "settled on a failed read");
    assert!(
        library.people_offer_photos().is_some(),
        "dropped on a failed read"
    );
    Ok(())
}

/// Only faces the People view shows for an import are counted: a face in no group
/// and suggested for no one has nothing to name there, so it offers nothing.
#[test]
fn an_import_whose_faces_show_nowhere_offers_nothing() -> Result<()> {
    let ctx = egui::Context::default();
    // Three photos of one person, and one of another alone: in no group.
    let (_d, path, ids) = catalog_of_faces(4, |i| if i < 3 { 0 } else { 1 })?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    library.people_imported(&ids[3..]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), None);
    assert_eq!(library.people_offer_photos(), None);
    // With a group among them, only the photos with a face to show count.
    library.people_imported(&ids[2..]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), Some(1));
    Ok(())
}

/// An import that added nothing leaves an offer as it was.
#[test]
fn an_import_of_nothing_keeps_the_offer() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    library.offer_people_for_tests(&ids, 3);
    library.people_imported(&[]);
    assert_eq!(library.people_offer(), Some(3));
    Ok(())
}

/// Leaving the People view however it is left, by the grid a Find Missing Photos
/// shows too, shows everyone when it opens again.
#[test]
fn the_people_view_shows_everyone_again_however_it_is_left() -> Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.offer_people_for_tests(&ids[..1], 1);
    {
        let mut host = e.library_host().unwrap();
        host.name_imported_people();
        assert_eq!(host.overview_groups_for_tests().len(), 1);
        host.show_grid_view();
    }
    window(&mut e, vec![]);
    let mut host = e.library_host().unwrap();
    host.open_people();
    assert_eq!(host.overview_groups_for_tests().len(), 2);
    // A search left typed doesn't hide the import's groups from Name People….
    host.ui.people.view.search_for_tests("Ann");
    host.close_people_view();
    host.offer_people_for_tests(&ids[..1], 1);
    host.name_imported_people();
    assert_eq!(host.overview_groups_for_tests().len(), 1);
    Ok(())
}

/// An offer comes once the import's own photos are scanned and grouped, while a
/// scan of older photos goes on.
#[test]
fn an_offer_doesnt_wait_for_older_photos_being_scanned() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    let generation = library.session.generation();
    library.people.scan_running_for_tests(generation);
    library.people_imported(&ids[..2]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert!(
        library.people.scanning_for_tests(),
        "the older scan goes on"
    );
    assert_eq!(library.people_offer(), Some(2));
    Ok(())
}

/// An offer comes once the scan under way is done with the import's photos, while
/// it goes on with older ones: the photos it has read count as scanned before the
/// list of photos to scan is read again.
#[test]
fn an_offer_comes_while_the_scan_that_read_the_import_goes_on() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    // Every photo is still to scan when the scan starts: the import's first.
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute_batch("DELETE FROM face_scans")?;
    library.resume_finding_people();
    assert_eq!(library.people_todo_for_tests().len(), 6);
    let generation = library.session.generation();
    library
        .people
        .scan_skipped_and_running_for_tests(ids[..2].to_vec(), generation);
    library.people_imported(&ids[..2]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert!(library.people.scanning_for_tests(), "the scan goes on");
    assert_eq!(library.people_offer(), Some(2));
    Ok(())
}

/// An offer waits while one of the import's photos couldn't be saved, even once a
/// later batch saves: that photo is counted as tried without its faces.
#[test]
fn an_offer_waits_while_a_photo_of_the_import_isnt_saved() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.session.catalog().faces(&FACES.key())?;
    let found = |photo: PhotoId, bbox: [f32; 4]| -> Result<FaceScan> {
        let face = faces.iter().find(|f| f.photo == photo).expect("a face");
        let n = ids
            .iter()
            .position(|p| *p == photo)
            .expect("one of the photos");
        let file = d.path().join("photos").join(format!("face-{n:03}.jpg"));
        Ok(FaceScan {
            photo,
            model: FACES.key(),
            identity: crate::storage::Identity::read(&file)?,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox,
                score: face.score,
                pixels: face.pixels,
                landmarks: face.landmarks,
                embedding: face.embedding.clone(),
            }],
        })
    };
    let broken = found(ids[0], [f32::NAN; 4])?;
    let good = found(ids[1], faces[1].bbox)?;
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    library.set_names_people_after_import(true)?;
    library.people_imported(&ids[..1]);
    let generation = library.session.generation();
    library
        .people
        .scan_found_for_tests(vec![broken], generation);
    library.poll_people(None, false, false);
    assert!(library.people.save_failing_for_tests(), "the save failed");
    library.people.scan_found_for_tests(vec![good], generation);
    library.poll_people(None, false, false);
    assert!(
        !library.people.save_failing_for_tests(),
        "a later save went through"
    );
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_offer(), None);
    assert!(
        library.people_offer_photos().is_some(),
        "dropped without its faces"
    );
    Ok(())
}

/// A photo whose faces couldn't be saved holds the offer only while it is in
/// the catalog: removed, no scan will ever save it.
#[test]
fn a_removed_photo_that_couldnt_be_saved_doesnt_hold_the_offer() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.session.catalog().faces(&FACES.key())?;
    let found = |photo: PhotoId, bbox: Option<[f32; 4]>| -> Result<FaceScan> {
        let face = faces.iter().find(|f| f.photo == photo).expect("a face");
        let n = ids
            .iter()
            .position(|p| *p == photo)
            .expect("one of the photos");
        let file = d.path().join("photos").join(format!("face-{n:03}.jpg"));
        Ok(FaceScan {
            photo,
            model: FACES.key(),
            identity: crate::storage::Identity::read(&file)?,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: bbox.unwrap_or(face.bbox),
                score: face.score,
                pixels: face.pixels,
                landmarks: face.landmarks,
                embedding: face.embedding.clone(),
            }],
        })
    };
    let broken = found(ids[0], Some([f32::NAN; 4]))?;
    let good = (ids[1..].iter())
        .map(|id| found(*id, None))
        .collect::<Result<Vec<_>>>()?;
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    library.set_names_people_after_import(true)?;
    library.people_imported(&ids[..3]);
    let generation = library.session.generation();
    library
        .people
        .scan_found_for_tests(vec![broken], generation);
    library.poll_people(None, false, false);
    assert!(library.people.save_failing_for_tests(), "the save failed");
    library.people.scan_found_for_tests(good, generation);
    library.poll_people(None, false, false);
    grouping_idle(&mut e);
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.people_offer(), None, "held by the photo not saved");
    assert!(library.people_offer_photos().is_some(), "not dropped");
    e.request_photo_delete(vec![ids[0]], false);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        e.events(&ctx);
        if e.file_ops.confirming() {
            e.confirm_file_op();
        }
        let library = e.core.library.as_ref().unwrap();
        if library.photo(ids[0]).is_none() && !e.core.activity.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        e.core.library.as_ref().unwrap().photo(ids[0]).is_none(),
        "removed"
    );
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.poll_people(None, false, false);
    assert_eq!(library.people_offer(), Some(2));
    Ok(())
}

/// An offer waits while grouping can't write its answer, rather than take the
/// import's faces, not grouped yet, for faces with nothing to name.
#[test]
fn an_offer_waits_while_grouping_fails() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    // The import's faces as a scan just found them: not grouped yet.
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute(
            "UPDATE faces SET cluster=NULL WHERE photo IN (?, ?, ?)",
            [ids[3].0, ids[4].0, ids[5].0],
        )?;
    library.people.forget_data_for_tests();
    library.people.fail_grouping_writes = true;
    library.reload_grouping_for_tests();
    library.people_imported(&ids[3..]);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert!(library.people.reloads_for_tests() > 0, "grouping failed");
    assert_eq!(library.people_offer(), None);
    assert!(
        library.people_offer_photos().is_some(),
        "dropped while grouping failed"
    );
    Ok(())
}

/// An offer waits while the catalog can't give the import's faces, rather than
/// take a failed read for none.
#[test]
fn an_offer_waits_while_the_faces_cant_be_read() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    library.people.forget_data_for_tests();
    library.people.fail_face_reads = true;
    library.people_imported(&ids[..2]);
    library.poll_people(None, false, false);
    assert_eq!(library.people_offer(), None);
    assert!(
        library.people_offer_photos().is_some(),
        "dropped on a failed read"
    );
    // Read again after a while, not on every frame.
    library.people.fail_face_reads = false;
    library.poll_people(None, false, false);
    assert_eq!(library.people_offer(), None);
    library.people.offer_read_again_now_for_tests();
    library.poll_people(None, false, false);
    assert_eq!(library.people_offer(), Some(2));
    Ok(())
}

/// A ready offer recounts or disappears when a person with import faces is hidden,
/// an imported photo is removed, or a face edit leaves no shown faces in the import.
#[test]
fn a_ready_offer_recounts_when_shown_faces_change() -> Result<()> {
    let ctx = egui::Context::default();
    // Photos 0..3 of one person, 3..6 of another.
    let (_d, path, ids) = catalog_of_faces(6, |i| i / 3)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);

    // Name the first person "Ann" so hiding/unhiding and face rejection apply.
    let ann_faces: Vec<FaceId> = e
        .core
        .library
        .as_mut()
        .unwrap()
        .people_data()
        .faces
        .iter()
        .filter(|f| ids[..3].contains(&f.photo))
        .map(|f| f.id)
        .collect();
    e.core.library.as_mut().unwrap().change_people(
        crate::catalog_session::PeopleEdit::Name(ann_faces, "Ann".into()),
        "Name Ann",
    );
    grouping_idle(&mut e);
    let ann = e
        .core
        .library
        .as_mut()
        .unwrap()
        .people_data()
        .people
        .iter()
        .find(|p| p.name == "Ann")
        .expect("Ann")
        .id;

    // Import includes Ann's 3 photos plus 1 photo from the second unnamed group.
    let library = e.core.library.as_mut().unwrap();
    library.set_names_people_after_import(true)?;
    library.people_imported(&ids[..4]);
    grouping_idle(&mut e);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(4));

    // A transient face-read failure during a ready-offer recount keeps the offer
    // standing and retries once the backoff passes.
    e.core.library.as_mut().unwrap().people.fail_face_reads = true;
    e.core.library.as_mut().unwrap().hide_person(ann, true)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .poll_people(None, false, false);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(4));
    e.core.library.as_mut().unwrap().people.fail_face_reads = false;
    e.core
        .library
        .as_mut()
        .unwrap()
        .poll_people(None, false, false);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(4));
    e.core
        .library
        .as_mut()
        .unwrap()
        .people
        .offer_read_again_now_for_tests();
    e.core
        .library
        .as_mut()
        .unwrap()
        .poll_people(None, false, false);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(1));

    // Unhiding Ann restores the count to 4, even if another photo of the import
    // re-entered the scan todo (for example after retry_people or checksums).
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute("DELETE FROM face_scans WHERE photo=?", [ids[1].0])?;
    e.core.library.as_mut().unwrap().retry_people();
    e.core.library.as_mut().unwrap().hide_person(ann, false)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .poll_people(None, false, false);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(4));

    // Removing the unnamed-group photo drops the count to Ann's 3 photos.
    e.request_photo_delete(vec![ids[3]], false);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        e.events(&ctx);
        if e.file_ops.confirming() {
            e.confirm_file_op();
        }
        if e.core.library.as_ref().unwrap().photo(ids[3]).is_none() && !e.core.activity.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    grouping_idle(&mut e);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(3));

    // Hiding Ann now leaves zero shown faces in the import, so the offer goes away.
    e.core.library.as_mut().unwrap().hide_person(ann, true)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .poll_people(None, false, false);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), None);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer_photos(), None);

    // Rejecting the sole face of an import via Loupe/People edit also drops the offer.
    e.core.library.as_mut().unwrap().hide_person(ann, false)?;
    let one_face = e
        .core
        .library
        .as_mut()
        .unwrap()
        .people_data()
        .faces
        .iter()
        .find(|f| f.photo == ids[0])
        .expect("face on ids[0]")
        .id;
    e.core.library.as_mut().unwrap().people_imported(&ids[..1]);
    grouping_idle(&mut e);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), Some(1));
    e.core.library.as_mut().unwrap().change_people(
        crate::catalog_session::PeopleEdit::Reject(vec![one_face], ann),
        "Not Ann",
    );
    grouping_idle(&mut e);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer(), None);
    assert_eq!(e.core.library.as_ref().unwrap().people_offer_photos(), None);
    Ok(())
}

/// The newest import's photos are scanned first, so their faces are offered soon.
#[test]
fn the_newest_import_is_scanned_first() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(3, |_| 0)?;
    let later = d.path().join("later");
    std::fs::create_dir(&later)?;
    std::fs::copy(d.path().join("photos/face-000.jpg"), later.join("new.jpg"))?;
    {
        let mut catalog = crate::catalog::Catalog::open(&path)?;
        catalog.add_folder(&later)?;
        catalog
            .db_for_tests()
            .execute("DELETE FROM face_scans WHERE photo=?", [ids[0].0])?;
    }
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    let new = *library
        .session
        .previous_import()
        .iter()
        .next()
        .expect("the later folder");
    let todo: Vec<PhotoId> = library
        .people_todo_for_tests()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(todo, [new, ids[0]]);
    Ok(())
}

/// Not Ann said of one frame of a burst holds for its other frames: a face nearer the
/// one rejected than to any of Ann's is no longer suggested for her, and goes to the
/// person it is nearest instead.
#[test]
fn not_them_said_of_one_frame_holds_for_its_twin() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    // In a plane: Ann at 0, 4 and 8 degrees, Ben at 90, and two frames of one burst
    // at 30 and 31, nearer Ann than Ben.
    let at = |degrees: f32| -> Vec<u8> {
        let r = degrees.to_radians();
        let mut v = vec![0.0f32; 16];
        v[0] = r.cos();
        v[1] = r.sin();
        v.into_iter().flat_map(f32::to_le_bytes).collect()
    };
    {
        let catalog = crate::catalog::Catalog::open(&path)?;
        let ids: Vec<i64> = catalog
            .faces(&FACES.key())?
            .iter()
            .map(|f| f.id.0)
            .collect();
        for (id, degrees) in ids.iter().zip([0.0, 4.0, 8.0, 90.0, 30.0, 31.0]) {
            catalog.db_for_tests().execute(
                "UPDATE faces SET embedding=? WHERE id=?",
                rusqlite::params![at(degrees), id],
            )?;
        }
    }
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library
        .session
        .catalog()
        .faces(&FACES.key())?
        .iter()
        .map(|f| f.id)
        .collect();
    library.change_people(
        PeopleEdit::Name(faces[..3].to_vec(), "Ann".into()),
        "Name Ann",
    );
    library.change_people(PeopleEdit::Name(vec![faces[3]], "Ben".into()), "Name Ben");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let people = library.session.catalog().people(&FACES.key())?;
    let person = |name: &str| people.iter().find(|p| p.name == name).map(|p| p.id);
    let (ann, ben) = (person("Ann").unwrap(), person("Ben").unwrap());
    let suggested = |library: &mut LibraryCore, face: FaceId| -> Option<PersonId> {
        library
            .session
            .catalog()
            .faces(&FACES.key())
            .unwrap()
            .into_iter()
            .find(|f| f.id == face && f.state == FaceState::Suggested)
            .and_then(|f| f.person)
    };
    assert_eq!(suggested(library, faces[4]), Some(ann));
    assert_eq!(suggested(library, faces[5]), Some(ann));

    library.change_people(PeopleEdit::Reject(vec![faces[4]], ann), "Not Ann");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(suggested(library, faces[4]), Some(ben));
    assert_eq!(suggested(library, faces[5]), Some(ben));
    Ok(())
}

/// A face found again where one rejected for a person was is still not them, for
/// grouping too: it is grouped with the faces like it rather than left out as
/// though suggested for them.
#[test]
fn a_face_found_again_stays_rejected_for_grouping() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(8, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.session.catalog().faces(&FACES.key())?;
    let named: Vec<FaceId> = faces[..4].iter().map(|f| f.id).collect();
    library.change_people(PeopleEdit::Name(named, "Ann".into()), "Name Ann");
    let ann = library.session.catalog().people(&FACES.key())?[0].id;
    let others: Vec<FaceId> = faces[4..].iter().map(|f| f.id).collect();
    library.change_people(PeopleEdit::Reject(others, ann), "Not Ann");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.session.catalog().faces(&FACES.key())?;
    let group = faces[4].cluster;
    assert!(group.is_some(), "the faces rejected are a group: {faces:?}");
    // The last one's file changed, and the face is found again where it was.
    let was = faces[7].clone();
    let file = library.photo(ids[7]).expect("a photo").path.clone();
    let mut bytes = std::fs::read(&file)?;
    bytes.push(0);
    std::fs::write(&file, bytes)?;
    let identity = crate::storage::Identity::read(&file)?;
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute("DELETE FROM photo_checksums WHERE photo=?", [ids[7].0])?;
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    let generation = library.session.generation();
    library.people.scan_found_for_tests(
        vec![FaceScan {
            photo: ids[7],
            model: FACES.key(),
            identity,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: was.bbox,
                score: was.score,
                pixels: was.pixels,
                landmarks: was.landmarks,
                embedding: was.embedding.clone(),
            }],
        }],
        generation,
    );
    library.poll_people(models_in(&models), false, false);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.session.catalog().faces(&FACES.key())?;
    let again = faces
        .iter()
        .find(|f| f.photo == ids[7])
        .expect("found again");
    assert_ne!(again.id, was.id);
    assert_eq!(
        library
            .session
            .catalog()
            .face_rejections()?
            .iter()
            .filter(|r| r.0 == again.id)
            .count(),
        1
    );
    assert_eq!((again.person, again.cluster), (None, group), "{again:?}");
    Ok(())
}

/// Turned off and on again, finding people scans what it didn't; Stop then on again
/// too. The photos it never got to are not taken for tried.
#[test]
fn turning_finding_people_on_again_resumes() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(2, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let empty = d.path().join("no-models");
    std::fs::create_dir(&empty)?;
    let run = |library: &mut LibraryCore| {
        library.poll_people(models_in(&empty), false, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while library.people.scanning_for_tests() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
            library.poll_people(models_in(&empty), false, false);
        }
    };
    run(library);
    assert!(library.people.failed_for_tests());
    library.set_finds_people(false)?;
    library.set_finds_people(true)?;
    library.poll_people(models_in(&empty), false, false);
    assert!(
        library.people_progress().is_some(),
        "on again, it scans again"
    );
    library.stop_finding_people();
    run(library);
    library.set_finds_people(true)?;
    library.poll_people(models_in(&empty), false, false);
    assert!(library.people_progress().is_some(), "resumed after Stop");
    Ok(())
}

/// With nothing changed, the photos to scan aren't worked out again every frame.
#[test]
fn the_photos_to_scan_are_read_only_when_something_changed() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    let models = tempfile::tempdir()?;
    library.poll_people(models_in(models.path()), false, false);
    let read = library.people.todo_reads;
    for _ in 0..20 {
        library.poll_people(models_in(models.path()), false, false);
    }
    assert_eq!(library.people.todo_reads, read);
    // A file operation holds the catalog: a scan under way stops with the reads.
    library.retry_people();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    library.poll_people(models_in(models.path()), false, false);
    assert!(library.people.scanning_for_tests());
    library.suspend_background_reads();
    assert!(!library.people.scanning_for_tests());
    library.poll_people(models_in(models.path()), false, false);
    assert!(
        !library.people.scanning_for_tests(),
        "held off while suspended"
    );
    Ok(())
}

/// A failed read of which photos were scanned isn't kept as nothing to scan: the
/// photos are worked out again after a while, though nothing else changed.
#[test]
fn photos_to_scan_that_could_not_be_read_are_read_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    library.people.fail_scan_reads = true;
    assert!(library.people_todo_for_tests().is_empty());
    // The window is told when to draw again for the retry, idle or not.
    let due = library.poll_people(None, false, false);
    assert!(
        due.is_some_and(|at| at > std::time::Instant::now()),
        "{due:?}"
    );
    library.people.fail_scan_reads = false;
    library.people.scan_reads_wait_over_for_tests();
    // A retry time passed but not yet acted on (no models, so no scan) asks for no
    // frame: asking for one at a time passed would ask for one every frame.
    assert_eq!(library.poll_people(None, false, false), None);
    assert_eq!(
        library.people_todo_for_tests().len(),
        3,
        "the failed read was kept"
    );
    Ok(())
}

/// A scan whose file changed after it was read (saved late, the file changed again) is
/// of a version the photo no longer has: it isn't saved, and the photo is scanned again.
/// One of the file as it is now is saved.
#[test]
fn a_scan_of_a_file_changed_since_it_was_read_is_not_saved() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let photo = library.people_todo_for_tests()[0].0;
    let file = library.photo(photo).expect("a photo").path.clone();
    let now = crate::storage::Identity::read(&file)?;
    let deletions = library.session.catalog().face_data_deletions()?;
    let scan_of = |identity| FaceScan {
        photo,
        model: FACES.key(),
        identity,
        size: (800, 600),
        orientation: Some(1),
        faces: vec![],
    };
    let older = crate::storage::Identity {
        size: now.size + 1,
        ..now.clone()
    };
    let generation = library.session.generation();
    library
        .people
        .scan_found_since_for_tests(vec![scan_of(older)], generation, deletions);
    library.poll_people(None, false, false);
    assert!(
        library
            .session
            .catalog()
            .face_scans(&FACES.key())?
            .is_empty()
    );
    assert_eq!(
        library.people_todo_for_tests().len(),
        1,
        "not scanned again"
    );
    library
        .people
        .scan_found_since_for_tests(vec![scan_of(now.clone())], generation, deletions);
    library.poll_people(None, false, false);
    assert_eq!(
        library.session.catalog().face_scans(&FACES.key())?[&photo],
        now
    );
    Ok(())
}

/// A scan's save refused because another window deleted all face data meanwhile (and
/// turned finding people on again) lets every photo be tried again, not only the batch it
/// was saving: the photos saved before may have lost their faces too.
#[test]
fn photos_tried_before_a_save_found_finding_people_off_are_tried_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let photos: Vec<PhotoId> = library
        .people_todo_for_tests()
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert_eq!(photos.len(), 3);
    library.people.tried_for_tests(photos[..2].iter().copied());
    let last = library.photo(photos[2]).expect("a photo").path.clone();
    let deletions = library.session.catalog().face_data_deletions()?;
    // Another window deletes all face data and turns finding people on again.
    let mut other = crate::catalog::Catalog::open(path.as_path())?;
    other.delete_face_data()?;
    other.set_finds_people(true)?;
    let generation = library.session.generation();
    library.people.scan_found_since_for_tests(
        vec![FaceScan {
            photo: photos[2],
            model: FACES.key(),
            identity: crate::storage::Identity::read(&last)?,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![],
        }],
        generation,
        deletions,
    );
    library.poll_people(None, false, false);
    assert!(library.finds_people());
    assert_eq!(
        library.people_todo_for_tests().len(),
        3,
        "photos left as tried"
    );
    Ok(())
}

/// When how many times face data was deleted can't be read, no scan starts (it could
/// not tell a scan from before a deletion), and the window is told when to try again.
#[test]
fn a_scan_waits_when_face_data_deletions_cant_be_read() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    library.people.fail_deletion_reads = true;
    let due = library.poll_people(models_in(&models), false, false);
    assert!(!library.people.scanning_for_tests(), "a scan started");
    assert!(
        due.is_some_and(|at| at > std::time::Instant::now()),
        "{due:?}"
    );
    Ok(())
}

/// A rescan that loses the face named Ann takes her keyword off the photo, and the
/// Library shows it at once. Its fields are read again as after a change of people,
/// so a field being typed in is saved first rather than cleared.
#[test]
fn a_rescan_that_takes_a_keyword_away_keeps_a_field_being_typed() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    let face = library
        .session
        .catalog()
        .faces(&FACES.key())?
        .into_iter()
        .find(|f| f.photo == ids[0])
        .expect("a face")
        .id;
    library.change_people(PeopleEdit::Name(vec![face], "Ann".into()), "Name Ann");
    assert_eq!(keywords(&e, ids[0]), ["Ann < People"]);
    let library = e.core.library.as_mut().unwrap();
    library.ui_signals = Default::default();
    // The file changed, and nothing is found in it now.
    let file = library.photo(ids[0]).expect("a photo").path.clone();
    let mut bytes = std::fs::read(&file)?;
    bytes.push(0);
    std::fs::write(&file, bytes)?;
    let identity = crate::storage::Identity::read(&file)?;
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute("DELETE FROM photo_checksums WHERE photo=?", [ids[0].0])?;
    let generation = library.session.generation();
    library.people.scan_found_for_tests(
        vec![FaceScan {
            photo: ids[0],
            model: FACES.key(),
            identity,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![],
        }],
        generation,
    );
    library.poll_people(None, false, false);
    let library = e.core.library.as_ref().unwrap();
    assert!(library.ui_signals.fields_reload, "fields not read again");
    assert!(
        !library.ui_signals.fields_clear,
        "a field being typed is dropped"
    );
    assert!(keywords(&e, ids[0]).is_empty());
    Ok(())
}

/// A grouping thread that died is started again, a few times, and finding people
/// isn't said to be at work once it is off.
#[test]
fn a_lost_grouping_thread_is_started_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.people.lose_grouping_for_tests();
    library.poll_people(None, false, false);
    library.poll_people(None, false, false);
    assert!(library.people.grouping_gone_for_tests() == Some(false));
    assert_eq!(library.people.restarts_for_tests(), 1);
    library.set_finds_people(false)?;
    library.poll_people(None, false, false);
    assert!(!library.finding_people());
    Ok(())
}

/// While the People view shows, no key acts on the photos the grid behind it would
/// select: ratings, flags, Select All, the arrows, Delete, Auto Settings, Rotate and
/// the Keyword Set keys do nothing.
#[test]
fn keys_dont_reach_the_hidden_grid() -> Result<()> {
    use egui::{Key, Modifiers};
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let mut library = e.library_host().unwrap();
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
        // Save Metadata to Files writes the selection's sidecars.
        (Key::S, Modifiers::COMMAND),
    ] {
        press(&mut e, key, modifiers);
    }
    let library = e.core.library.as_ref().unwrap();
    assert!(!library.sidecar_writer_busy(), "sidecars are being written");
    assert!(library.people_open());
    assert_eq!(library.session.photos().len(), 3, "no virtual copy made");
    let a = library.photo(ids[0]).unwrap();
    assert_eq!((a.rating, a.flag, a.label.as_str()), (0, 0, ""));
    assert!(a.keywords.is_empty());
    assert_eq!(library.selected_ids(), vec![ids[0]]);
    assert!(!e.core.activity.is_busy(), "a batch started");
    Ok(())
}

/// New Collection, from its key or the sidebar, offers the selected photos, which the
/// People view hides: there it offers none.
#[test]
fn new_collection_offers_none_of_the_photos_the_people_view_hides() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let mut library = e.library_host().unwrap();
    library.select(Some(ids[0]));
    library.open_people();
    press(&mut e, egui::Key::N, egui::Modifiers::COMMAND);
    let offered = |e: &Editor| match &e.library_ui.as_ref().unwrap().collection_dialog {
        Some(crate::app::library::collection_edit::CollectionDialog::Create {
            photos,
            include,
            ..
        }) => Some((photos.clone(), *include)),
        _ => None,
    };
    assert_eq!(offered(&e), Some((vec![], false)));
    e.library_ui.as_mut().unwrap().collection_dialog = None;
    let mut library = e.library_host().unwrap();
    library.ask_create_collection(false, None);
    assert_eq!(offered(&e), Some((vec![], false)));
    // Off the People view, the selection is offered.
    let mut library = e.library_host().unwrap();
    library.close_people_view();
    library.ask_create_collection(false, None);
    assert_eq!(offered(&e), Some((vec![ids[0]], true)));
    Ok(())
}

/// The right panel's controls act on the photos selected, which the People view hides:
/// there they are drawn off, and a click on one does nothing.
#[test]
fn the_right_panel_leaves_the_photos_the_people_view_hides() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    e.onboarding.visible = false;
    e.context.enable_accesskit();
    let mut library = e.library_host().unwrap();
    library.select(Some(ids[0]));
    library.open_people();
    click_on(&mut e, "Auto Settings");
    assert!(!e.core.activity.is_busy(), "a batch started");
    click_on(&mut e, "Edit Capture Time…");
    assert!(
        e.library_ui.as_ref().unwrap().capture_time.is_none(),
        "Edit Capture Time opened"
    );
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
    let library = e.core.library.as_mut().unwrap();
    let grouped = |library: &LibraryCore| {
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
    // A grouping thread whose first read fails, then a change of one face.
    library
        .people
        .grouping_after_a_failed_read_for_tests(reader, &one);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while library.people.reloads_for_tests() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the change was answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, false, false);
        assert_eq!(
            grouped(library),
            6,
            "nothing written from a partial grouping"
        );
    }
    assert_eq!(grouped(library), 6, "nothing written from the failed read");
    while library.people.reloads_for_tests() != 0 {
        assert!(std::time::Instant::now() < deadline, "never read again");
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, false, false);
    }
    assert_eq!(grouped(library), 6);
    Ok(())
}

/// A grouping answer that couldn't be written (the catalog busy) isn't lost: grouping
/// reads every face again and answers anew, as when it couldn't read them.
#[test]
fn a_grouping_that_could_not_be_written_is_worked_out_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let grouped = |library: &LibraryCore| {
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
    library
        .session
        .catalog_mut_for_tests()
        .db_for_tests()
        .execute("UPDATE faces SET cluster=NULL", [])?;
    library.people.fail_grouping_writes = true;
    library.reload_grouping_for_tests();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while library.people.reloads_for_tests() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the answer not written is worked out again"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, false, false);
    }
    library.people.fail_grouping_writes = false;
    while grouped(library) != 6 {
        assert!(std::time::Instant::now() < deadline, "grouped again");
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, false, false);
    }
    assert_eq!(library.people.reloads_for_tests(), 0);
    Ok(())
}

/// Grouping that finds finding people turned off when it writes (another window
/// turned it off) stops, as when it is turned off here: no grouping thread is started
/// again in the same frame, and no scan starts.
#[test]
fn grouping_that_finds_people_off_when_it_writes_starts_no_other() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    library.reload_grouping_for_tests();
    library.people.wait_for_grouping_for_tests();
    // The other window, on the same file.
    crate::catalog::Catalog::open(path.as_path())?.set_finds_people(false)?;
    library.poll_people(models_in(&models), false, false);
    assert!(!library.finds_people());
    assert!(
        library.people.grouping_busy_for_tests().is_none(),
        "grouping started again while off"
    );
    assert!(!library.people.scanning_for_tests(), "scanning while off");
    Ok(())
}

/// A failed read of whether finding people is on isn't kept as off: the window is told
/// when to read it again, and then finds it on.
#[test]
fn a_failed_read_of_the_people_setting_is_read_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.set_finds_people(true)?;
    library.people = Default::default();
    library.people.fail_setting_reads = true;
    assert!(!library.finds_people());
    let due = library.poll_people(None, false, false);
    assert!(
        due.is_some_and(|at| at > std::time::Instant::now()),
        "{due:?}"
    );
    library.people.fail_setting_reads = false;
    // Not read again before its time.
    assert!(!library.finds_people());
    library.people.scan_reads_wait_over_for_tests();
    assert!(library.finds_people());
    // Turned on or off meanwhile, nothing is left to read again.
    library.people = Default::default();
    library.people.fail_setting_reads = true;
    assert!(!library.finds_people());
    library.set_finds_people(false)?;
    assert_eq!(library.poll_people(None, false, false), None);
    Ok(())
}

/// A new grouping thread doesn't inherit an earlier one's spent retries: after the
/// earlier one gave up for good, the new one's failed answer is still worked out
/// again.
#[test]
fn a_new_grouping_retries_what_an_earlier_one_gave_up_on() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.people.give_up_for_good_for_tests();
    library.set_finds_people(false)?;
    library.set_finds_people(true)?;
    library.people.fail_grouping_writes = true;
    library.poll_people(None, false, false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while library.people.grouping_loads_for_tests().unwrap_or(0) < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "the new grouping's failed answer isn't worked out again"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_people(None, false, false);
    }
    assert!((1..=3).contains(&library.people.reloads_for_tests()));
    Ok(())
}

/// A scan whose faces can't be saved isn't started again at once, frame after frame:
/// its photos wait for the next online check, and the failure is said once.
#[test]
fn a_scan_that_cannot_be_saved_waits_and_says_so_once() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    let photo = library.session.photos()[0].path.clone();
    let unsavable = || FaceScan {
        photo: ids[0],
        model: FACES.key(),
        identity: crate::storage::Identity::read(&photo).unwrap(),
        size: (800, 600),
        orientation: Some(1),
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
        library
            .people
            .scan_found_for_tests(vec![unsavable()], generation);
        library.poll_people(models_in(&models), false, false);
        library.poll_people(models_in(&models), false, false);
        assert!(
            !library.people.scanning_for_tests(),
            "started again at once"
        );
    }
    assert!(
        library.people.save_failing_for_tests(),
        "said, once, until a save succeeds"
    );
    // The next online check tries it again.
    library.retry_people();
    library.poll_people(models_in(&models), false, false);
    assert!(library.people.scanning_for_tests());
    Ok(())
}

/// Grouping that gave up reading the faces reads them again later, and groups.
#[test]
fn grouping_that_gave_up_reads_again_later() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(6, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    // Given up: as after a few failed reads, and the wait over.
    library.people.give_up_reading_for_tests();
    library.poll_people(None, false, false);
    assert!(!library.people.reads_again_later_for_tests());
    assert_eq!(library.people.reloads_for_tests(), 0);
    assert!(
        library.people.grouping_busy_for_tests() == Some(true),
        "reading again"
    );
    settle_grouping(&mut e);
    assert_eq!(
        e.core.library.as_ref().unwrap().people.rounds_for_tests(),
        0
    );
    Ok(())
}

/// One frame of the whole window given `events`, and its accessibility tree.
fn window(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    window_held(e, events, egui::Modifiers::NONE)
}

/// [`window`] with `modifiers` held.
fn window_held(
    e: &mut Editor,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    // Held for this frame alone: egui keeps the last told.
    let events = std::iter::once(egui::Event::ModifiersChanged(modifiers))
        .chain(events)
        .collect();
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

/// `text` typed, then `key` pressed and let go, as a real key is: a key held from an
/// earlier frame is no new press.
fn typed(text: &str, key: egui::Key) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::Text(text.into())];
    events.extend(pressed(key, egui::Modifiers::NONE));
    events
}

/// `key` pressed and let go.
fn pressed(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        })
        .into()
}

/// The People overview with two unnamed groups, drawn, its tiles' faces cut out.
fn overview_of_groups() -> Result<(tempfile::TempDir, Editor, egui::Context)> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let (d, path, _) = catalog_of_faces(8, |i| usize::from(i >= 5))?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    e.library_host().unwrap().open_people();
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
    assert!(
        e.library_ui
            .as_ref()
            .unwrap()
            .people
            .view
            .naming_text()
            .is_some_and(str::is_empty)
    );
    // Escape: nothing named, no field.
    window(&mut e, key_down(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        e.library_ui
            .as_ref()
            .unwrap()
            .people
            .view
            .naming_text()
            .is_none()
    );
    let library = e.core.library.as_mut().unwrap();
    assert!(library.people_data().people.is_empty());
    // Again, and a name typed with Enter.
    click_on(&mut e, "Unnamed group, 5 Photos");
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    let library = e.core.library.as_mut().unwrap();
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
    assert!(
        e.library_ui.as_ref().unwrap().people.view.person.is_some(),
        "her page"
    );
    click_on(&mut e, "Ann");
    assert!(
        e.library_ui.as_ref().unwrap().people.view.renaming_text() == Some("Ann"),
        "her name in a field"
    );
    // Escape keeps the name.
    window(&mut e, key_down(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        e.library_ui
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
        e.core
            .library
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
    let library = e.core.library.as_mut().unwrap();
    let data = library.people_data();
    let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "");
    let group = tiles[1].group.expect("a group");
    // Focus the tile, as Tab would.
    ctx.memory_mut(|m| m.request_focus(view::tile_id(None, Some(group))));
    window(&mut e, vec![]);
    window(&mut e, key_down(egui::Key::Enter, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        e.library_ui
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
    let library = e.core.library.as_mut().unwrap();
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

/// Ann named for the 5-photo group, through the view; her id and one of her faces'
/// photos, with the keyword naming gave it.
fn ann_named(e: &mut Editor) -> (PersonId, FaceId, PhotoId) {
    click_on(e, "Unnamed group, 5 Photos");
    window(e, typed("Ann", egui::Key::Enter));
    window(e, vec![]);
    let library = e.core.library.as_mut().unwrap();
    let data = library.people_data();
    let ann = data.people.iter().find(|p| p.name == "Ann").unwrap().id;
    let face = data
        .faces
        .iter()
        .find(|f| f.person == Some(ann) && f.state == FaceState::Confirmed)
        .unwrap()
        .clone();
    (ann, face.id, face.photo)
}

/// What a face is now: its person and state, and whether it was said not to be `person`.
fn face_now(e: &mut Editor, face: FaceId, person: PersonId) -> (Option<PersonId>, FaceState, bool) {
    let library = e.core.library.as_mut().unwrap();
    let f = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.id == face)
        .unwrap()
        .clone();
    let rejected = library
        .session
        .catalog()
        .face_rejections()
        .unwrap()
        .contains(&(face, person));
    (f.person, f.state, rejected)
}

/// A confirmed face is said not to be its person from under it on their page: nobody's,
/// never suggested for them again, the keyword naming gave its photo taken back; one
/// step for Undo.
#[test]
fn a_confirmed_face_is_not_them_from_their_page() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    click_on(&mut e, "Ann, 5 Photos");
    // The first face's ✗.
    click_on(&mut e, "Not Ann");
    let library = e.core.library.as_mut().unwrap();
    let rejected: Vec<FaceId> = library
        .session
        .catalog()
        .face_rejections()?
        .into_iter()
        .filter(|(_, p)| *p == ann)
        .map(|(f, _)| f)
        .collect();
    let [face] = rejected[..] else {
        panic!("one face said not to be Ann: {rejected:?}")
    };
    let photo = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.id == face)
        .unwrap()
        .photo;
    assert_eq!(
        face_now(&mut e, face, ann),
        (None, FaceState::Unnamed, true)
    );
    assert!(
        keywords(&e, photo).is_empty(),
        "the keyword naming gave goes"
    );
    let ann_photos =
        |e: &mut Editor| e.core.library.as_mut().unwrap().people_data().people[0].photos;
    assert_eq!(ann_photos(&mut e), 4);
    e.sync_undo();
    e.undo();
    assert_eq!(
        face_now(&mut e, face, ann),
        (Some(ann), FaceState::Confirmed, false)
    );
    assert_eq!(keywords(&e, photo), ["Ann < People"]);
    assert_eq!(ann_photos(&mut e), 5);
    Ok(())
}

/// A named face is said not to be its person from its box in the Loupe, with a
/// right-click; Name… names it someone else there.
#[test]
fn a_named_face_is_not_them_from_the_loupe() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, face, photo) = ann_named(&mut e);
    let mut library = e.library_host().unwrap();
    library.view = crate::app::library::core::View::Grid;
    library.ui.people.show_boxes = true;
    library.select(Some(photo));
    library.open_loupe();
    // Once the photo is shown: its preview is decoded in the background.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let at = loop {
        let tree = window(&mut e, vec![]);
        if let Some(label) = labelled(&tree, "Ann") {
            break centre(label);
        }
        assert!(std::time::Instant::now() < deadline, "her box's name");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    window(&mut e, vec![egui::Event::PointerMoved(at), button(true)]);
    window(&mut e, vec![button(false)]);
    click_on(&mut e, "Not Ann");
    assert_eq!(
        face_now(&mut e, face, ann),
        (None, FaceState::Unnamed, true)
    );
    assert!(keywords(&e, photo).is_empty());
    Ok(())
}

// Naming in the Loupe and the People view's fields and choices (pch's review of #1379).

/// The Loupe opened on `photo`, its faces' boxes shown, once its preview is drawn.
fn loupe_on(e: &mut Editor, photo: PhotoId, label: &str) {
    let mut library = e.library_host().unwrap();
    library.view = crate::app::library::core::View::Grid;
    library.ui.people.show_boxes = true;
    library.select(Some(photo));
    library.open_loupe();
    drawn_with(e, label);
}

/// Draws the window until it shows `label`, once the photo's preview is decoded in
/// the background.
fn drawn_with(e: &mut Editor, label: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while labelled(&window(e, vec![]), label).is_none() {
        assert!(std::time::Instant::now() < deadline, "no {label:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Clicks the face label `label` in the Loupe, and draws the frame its name field
/// asks for at once.
fn name_field_on(e: &mut Editor, label: &str) {
    click_on(e, label);
    window(e, vec![]);
}

/// The face being named in the Loupe, while its field is open.
fn naming_in_loupe(e: &Editor) -> Option<FaceId> {
    e.library_ui.as_ref().unwrap().people.boxes.naming_face()
}

/// The Loupe is still open on `photo`, at Fit.
fn loupe_still_on(e: &Editor, photo: PhotoId) {
    let library = e.core.library.as_ref().unwrap();
    assert!(library.loupe_open(), "the Loupe stays open");
    assert_eq!(library.selected(), Some(photo), "on the same photo");
}

/// A face is named where it is in the Loupe: a click on its label puts a field
/// there, Enter names it, Escape leaves it as it was, Enter with the name cleared
/// unnames it, and a click elsewhere closes the field. The keys go to the field, not
/// to the Loupe, which stays open on the photo.
#[test]
fn a_face_is_named_in_the_loupe() -> Result<()> {
    let (_d, mut e, ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let other = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.person != Some(ann))
        .unwrap()
        .clone();
    loupe_on(&mut e, other.photo, "Who is this?");
    // A name typed, with Enter.
    name_field_on(&mut e, "Who is this?");
    assert_eq!(naming_in_loupe(&e), Some(other.id), "a field");
    assert!(ctx.memory(|m| m.focused()).is_some(), "with the focus");
    window(&mut e, typed("Bo", egui::Key::Enter));
    window(&mut e, vec![]);
    assert_eq!(naming_in_loupe(&e), None, "Enter closes the field");
    assert_eq!(photos_of(&mut e, "Bo"), 1, "and names the face");
    loupe_still_on(&e, other.photo);
    // Escape: the name stays.
    name_field_on(&mut e, "Bo");
    assert_eq!(naming_in_loupe(&e), Some(other.id));
    window(&mut e, key_down(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert_eq!(naming_in_loupe(&e), None, "Escape closes the field");
    assert_eq!(photos_of(&mut e, "Bo"), 1, "and keeps the name");
    loupe_still_on(&e, other.photo);
    // The name cleared, with Enter: the face is nobody's.
    name_field_on(&mut e, "Bo");
    let mut clear = vec![];
    for _ in 0..2 {
        clear.extend(pressed(egui::Key::Backspace, egui::Modifiers::NONE));
    }
    clear.extend(pressed(egui::Key::Enter, egui::Modifiers::NONE));
    window(&mut e, clear);
    window(&mut e, vec![]);
    assert_eq!(naming_in_loupe(&e), None);
    let library = e.core.library.as_mut().unwrap();
    let now = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.id == other.id)
        .unwrap()
        .clone();
    assert_eq!((now.person, now.state), (None, FaceState::Unnamed));
    loupe_still_on(&e, other.photo);
    // A click elsewhere (on the toolbar's empty end) closes the field.
    name_field_on(&mut e, "Who is this?");
    assert_eq!(naming_in_loupe(&e), Some(other.id));
    let elsewhere = egui::pos2(1390., 890.);
    let [down, up] = press_and_release(elsewhere);
    window(&mut e, down);
    window(&mut e, up);
    window(&mut e, vec![]);
    assert_eq!(
        naming_in_loupe(&e),
        None,
        "a click elsewhere closes the field"
    );
    Ok(())
}

/// A key pressed in the frames right after the click on a face's label, before its
/// field holds the focus with its own keys, goes to the field: P doesn't flag the
/// photo, and Escape closes the field but not the Loupe. Review round 1, app finding 4.
#[test]
fn keys_right_after_the_click_go_to_the_name_field() -> Result<()> {
    let cases = [("P", 0), ("P", 1), ("Escape", 0), ("Escape", 1)];
    for (key, later) in cases {
        let events = || match key {
            "P" => typed("P", egui::Key::P),
            _ => pressed(egui::Key::Escape, egui::Modifiers::NONE),
        };
        let (_d, mut e, _ctx) = overview_of_groups()?;
        let (ann, _, _) = ann_named(&mut e);
        let library = e.core.library.as_mut().unwrap();
        let other = library
            .people_data()
            .faces
            .iter()
            .find(|f| f.person != Some(ann))
            .unwrap()
            .clone();
        let flag = library.photo(other.photo).unwrap().flag;
        loupe_on(&mut e, other.photo, "Who is this?");
        let tree = window(&mut e, vec![]);
        let node = labelled(&tree, "Who is this?").unwrap().clone();
        let [down, up] = press_and_release(centre(&node));
        window(&mut e, down);
        window(&mut e, up);
        for _ in 0..later {
            window(&mut e, vec![]);
        }
        window(&mut e, events());
        window(&mut e, vec![]);
        window(&mut e, vec![]);
        let case = format!("{key}, {later} frame(s) after the click");
        loupe_still_on(&e, other.photo);
        let library = e.core.library.as_ref().unwrap();
        assert_eq!(
            library.photo(other.photo).unwrap().flag,
            flag,
            "{case}: flagged"
        );
        let naming = naming_in_loupe(&e);
        if key == "Escape" {
            assert_eq!(naming, None, "{case}: the field stays open");
        } else {
            assert_eq!(naming, Some(other.id), "{case}: the field closed");
            let typed = e.library_ui.as_ref().unwrap().people.boxes.naming_text();
            assert_eq!(typed, Some("P"), "{case}: the P went elsewhere");
        }
    }
    Ok(())
}

/// A name field open over the Loupe that is no longer drawn (finding people turned
/// off) holds no keys: P flags the photo and Escape closes the Loupe again.
#[test]
fn a_name_field_not_drawn_holds_no_keys() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let other = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.person != Some(ann))
        .unwrap()
        .clone();
    let flag = library.photo(other.photo).unwrap().flag;
    loupe_on(&mut e, other.photo, "Who is this?");
    name_field_on(&mut e, "Who is this?");
    assert_eq!(naming_in_loupe(&e), Some(other.id));
    e.core.library.as_mut().unwrap().set_finds_people(false)?;
    for _ in 0..3 {
        window(&mut e, vec![]);
    }
    window(&mut e, typed("P", egui::Key::P));
    window(&mut e, vec![]);
    let library = e.core.library.as_ref().unwrap();
    assert_ne!(
        library.photo(other.photo).unwrap().flag,
        flag,
        "P didn't flag"
    );
    window(&mut e, pressed(egui::Key::Escape, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert!(
        !e.core.library.as_ref().unwrap().loupe_open(),
        "Escape didn't close the Loupe"
    );
    Ok(())
}

/// A face's name field open in the Loupe is let go of once its face is gone from the
/// photo, here found again under another id by a new scan of the photo, rather than
/// stay open with no face to draw it on. Review round 1, app finding 6.
#[test]
fn a_name_field_goes_with_its_face() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let other = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.person != Some(ann))
        .unwrap()
        .clone();
    loupe_on(&mut e, other.photo, "Who is this?");
    name_field_on(&mut e, "Who is this?");
    assert_eq!(naming_in_loupe(&e), Some(other.id));
    // The photo scanned again, after its file changed: another face is found.
    let library = e.core.library.as_mut().unwrap();
    let file = library.photo(other.photo).expect("a photo").path.clone();
    face_photo(3, 0.2, 0.2, 160.).0.save(&file)?;
    library.wait_for_availability();
    library.start_checksums();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while library.session.reading_checksums() {
        assert!(std::time::Instant::now() < deadline, "never checksummed");
        std::thread::sleep(std::time::Duration::from_millis(5));
        // Drain any thumbnail/screen preview still in flight from the Loupe
        // frames above so foreground preview pause clears cleanly.
        library.poll_previews();
        library.sync_availability_pause(false);
    }
    library.poll_checksums();
    let read = FaceScan {
        photo: other.photo,
        model: FACES.key(),
        identity: crate::storage::Identity::read(&file)?,
        size: (800, 600),
        orientation: Some(1),
        faces: vec![FoundFace {
            bbox: [0.1, 0.1, 0.2, 0.2],
            score: 0.9,
            pixels: 176.,
            landmarks: [[0.1, 0.1]; 5],
            embedding: vector(0, 1),
        }],
    };
    let generation = library.session.generation();
    library.people.scan_found_for_tests(vec![read], generation);
    library.poll_people(None, false, false);
    assert!(
        !library.people_data().faces.iter().any(|f| f.id == other.id),
        "the face is still there"
    );
    window(&mut e, vec![]);
    window(&mut e, vec![]);
    assert_eq!(naming_in_loupe(&e), None, "the field stays open");
    loupe_still_on(&e, other.photo);
    Ok(())
}

/// A face's name field left open in the Loupe is gone once the Loupe shows another
/// photo or closes: back on the photo, its face is boxed as before, not with a field
/// that can no longer take the focus.
#[test]
fn a_name_field_is_left_with_its_photo() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, face, photo) = ann_named(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let other = library
        .people_data()
        .faces
        .iter()
        .find(|f| f.person != Some(ann))
        .unwrap()
        .photo;
    loupe_on(&mut e, photo, "Ann");
    name_field_on(&mut e, "Ann");
    assert_eq!(naming_in_loupe(&e), Some(face));
    // Another photo, as the filmstrip or an arrow key shows it, and back.
    e.core.library.as_mut().unwrap().select(Some(other));
    drawn_with(&mut e, "Who is this?");
    e.core.library.as_mut().unwrap().select(Some(photo));
    drawn_with(&mut e, "Ann");
    assert_eq!(naming_in_loupe(&e), None, "the field went with its photo");
    // The Loupe closed and opened again.
    name_field_on(&mut e, "Ann");
    assert_eq!(naming_in_loupe(&e), Some(face));
    e.library_host().unwrap().close_loupe();
    window(&mut e, vec![]);
    e.library_host().unwrap().open_loupe();
    drawn_with(&mut e, "Ann");
    assert_eq!(naming_in_loupe(&e), None, "the field went with the Loupe");
    Ok(())
}

/// One pass of `library`'s face boxes for `photo` over `area`, the photo shown in
/// `shown` and its points placed by `to_screen` (`None` behind the camera): the
/// outlines drawn, and whether a face's label is there to click.
fn boxes_drawn(
    ctx: &egui::Context,
    library: &mut Library,
    photo: PhotoId,
    area: egui::Rect,
    shown: egui::Rect,
    to_screen: impl Fn([f32; 2]) -> Option<egui::Pos2>,
) -> (Vec<egui::Rect>, bool) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(area),
            ..Default::default()
        },
        |ui| library.face_boxes(ui, photo, area, shown, 800. / 600., &to_screen),
    );
    output.textures_delta.clear();
    let outlines = output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Rect(r) if r.stroke.width > 0. => Some(r.rect),
            _ => None,
        })
        .collect();
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility");
    (outlines, labelled(&tree, "Who is this?").is_some())
}

/// A face is boxed in the Loupe as the edit shows its photo: turned with Straighten,
/// its box is still around it, not a sliver; cropped away, it has no box and no
/// label to click in the margin around the photo.
#[test]
fn faces_are_boxed_where_the_edit_shows_them() -> Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (_d, path, ids) = catalog_of_faces(1, |_| 0)?;
    let mut library = Library::load(&path, ctx.clone())?;
    library.ui.people.show_boxes = true;
    let [_, _, w, h] = library.people_data().faces[0].bbox;
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.));
    // The whole 800 x 600 photo, turned 45 degrees about its middle.
    let shown = egui::Rect::from_center_size(area.center(), egui::vec2(800., 600.));
    let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
    let turned = |[u, v]: [f32; 2]| {
        let (x, y) = ((u - 0.5) * 800., (v - 0.5) * 600.);
        Some(shown.center() + egui::vec2(x * cos - y * sin, x * sin + y * cos))
    };
    let (outlines, labelled) = boxes_drawn(&ctx, &mut library, ids[0], area, shown, turned);
    let [outline] = outlines[..] else {
        panic!("one box: {outlines:?}")
    };
    // Around the turned face: its box's corners turned span this much each way.
    let across = (w * 800. + h * 600.) * cos;
    assert!(
        outline.width() > across * 0.95 && outline.height() > across * 0.95,
        "{outline:?} around a face {across} across"
    );
    assert!(labelled);
    // Cropped to the photo's right third: the face, in its middle, is cut away.
    let full = egui::Rect::from_min_size(egui::pos2(100., 100.), egui::vec2(800., 600.));
    let shown = full.with_min_x(full.left() + 800. * 0.7);
    let placed = |[u, v]: [f32; 2]| Some(full.min + egui::vec2(u * 800., v * 600.));
    let (outlines, labelled) = boxes_drawn(&ctx, &mut library, ids[0], area, shown, placed);
    assert!(outlines.is_empty(), "no box: {outlines:?}");
    assert!(!labelled, "no label to click");
    // Upright's perspective putting a corner of the face behind the camera: no box
    // and no label, as in an export, rather than a box mirrored across the photo.
    let behind = |[u, v]: [f32; 2]| (u < 0.45).then(|| full.min + egui::vec2(u * 800., v * 600.));
    let (outlines, labelled) = boxes_drawn(&ctx, &mut library, ids[0], area, full, behind);
    assert!(
        outlines.is_empty(),
        "no box behind the camera: {outlines:?}"
    );
    assert!(!labelled, "no label behind the camera");
    Ok(())
}

/// What is typed in a group's name field in the overview, while it is open.
fn naming_group(e: &Editor) -> Option<String> {
    e.library_ui
        .as_ref()
        .unwrap()
        .people
        .view
        .naming_text()
        .map(str::to_string)
}

/// A click on an empty part of the overview, below its tiles.
fn click_aside(e: &mut Editor) {
    let [down, up] = press_and_release(egui::pos2(700., 640.));
    window(e, down);
    window(e, up);
    window(e, vec![]);
}

/// A group's name field in the overview closes with Enter on no name, with a click
/// elsewhere, and when a person's page opens; a click on a name it suggests still
/// names the group.
#[test]
fn a_groups_name_field_closes_when_left() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    ann_named(&mut e);
    // Enter on no name.
    click_on(&mut e, "Unnamed group, 3 Photos");
    assert_eq!(naming_group(&e).as_deref(), Some(""));
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(naming_group(&e), None, "Enter on no name closes the field");
    // A click elsewhere.
    click_on(&mut e, "Unnamed group, 3 Photos");
    click_aside(&mut e);
    assert_eq!(naming_group(&e), None, "a click elsewhere closes the field");
    // A person's page opened, and back.
    click_on(&mut e, "Unnamed group, 3 Photos");
    click_on(&mut e, "Ann, 5 Photos");
    assert!(e.library_ui.as_ref().unwrap().people.view.person.is_some());
    click_on(&mut e, "‹ People");
    assert_eq!(naming_group(&e), None, "opening a page closes the field");
    // A name suggested, clicked.
    click_on(&mut e, "Unnamed group, 3 Photos");
    window(&mut e, vec![egui::Event::Text("A".into())]);
    click_on(&mut e, "Ann · 5 Photos");
    assert_eq!(naming_group(&e), None);
    assert_eq!(photos_of(&mut e, "Ann"), 8, "the group is hers");
    Ok(())
}

/// Groups chosen and then searched out of sight are no longer chosen: Return and a
/// name don't make a person of no faces.
#[test]
fn groups_searched_out_of_sight_are_not_named() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    ann_named(&mut e);
    click_with(&mut e, "Unnamed group, 3 Photos", egui::Modifiers::COMMAND);
    assert!(labelled(&window(&mut e, vec![]), "1 groups chosen").is_some());
    click_on(&mut e, "Search People");
    window(&mut e, vec![egui::Event::Text("Ann".into())]);
    click_aside(&mut e);
    let tree = window(&mut e, vec![]);
    assert!(
        labelled(&tree, "Unnamed group, 3 Photos").is_none(),
        "searched away"
    );
    assert!(
        labelled(&tree, "1 groups chosen").is_none(),
        "and not chosen"
    );
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    window(&mut e, typed("Bo", egui::Key::Enter));
    window(&mut e, vec![]);
    let library = e.core.library.as_mut().unwrap();
    let names: Vec<String> = library
        .people_data()
        .people
        .iter()
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(names, ["Ann"], "no one named of no faces");
    Ok(())
}

/// The faces whose cut-outs were asked for.
fn crops_asked(e: &Editor) -> Vec<FaceId> {
    e.library_ui
        .as_ref()
        .unwrap()
        .people
        .crops
        .as_ref()
        .map(|c| c.requested.clone())
        .unwrap_or_default()
}

/// One frame of the whole window at `size`.
fn window_at(e: &mut Editor, size: egui::Vec2) {
    let mut output = e.context.clone().run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
}

/// The overview asks for the faces of the tiles on screen (and a row more), not
/// for every tile at once.
#[test]
fn the_overview_cuts_out_only_the_faces_on_screen() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path) = crowd()?;
    let mut e = editor_of(&path, &ctx)?;
    let mut library = e.library_host().unwrap();
    library.stop_finding_people();
    library.open_people();
    let data = library.people_data();
    let tiles = view::tiles(&data.faces, &data.people, view::Sort::Name, false, "").len();
    window_at(&mut e, egui::vec2(1400., 420.));
    let asked = crops_asked(&e).len();
    assert!(asked > 0, "the faces on screen are asked for");
    assert!(asked < tiles, "{asked} of {tiles} asked for");
    Ok(())
}

/// A face whose photo is offline isn't cut out: its file would only fail to be
/// read, or hang on a network share.
#[test]
fn faces_of_offline_photos_are_not_cut_out() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, ids) = catalog_of_faces(2, |_| 0)?;
    std::fs::remove_file(d.path().join("photos").join("face-000.jpg"))?;
    let mut e = editor_of(&path, &ctx)?;
    // The drives' first check, answered after the online check, starts that again
    // while a photo is offline: both are waited for.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window_at(&mut e, egui::vec2(1400., 900.));
        e.core.library.as_ref().unwrap().volumes.wait();
        window_at(&mut e, egui::vec2(1400., 900.));
        if !e.core.library.as_ref().unwrap().availability.checking() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never checked");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<StoredFace> = library.people_data().faces.clone();
    library.change_people(
        PeopleEdit::Name(faces.iter().map(|f| f.id).collect(), "Ann".into()),
        "Name Ann",
    );
    let ann = library.people_data().people[0].id;
    let mut library = e.library_host().unwrap();
    library.open_people();
    library.ui.people.view.person = Some(ann);
    window_at(&mut e, egui::vec2(1400., 900.));
    let asked = crops_asked(&e);
    let of = |photo: PhotoId| faces.iter().find(|f| f.photo == photo).unwrap().id;
    assert!(asked.contains(&of(ids[1])), "the online face is cut out");
    assert!(!asked.contains(&of(ids[0])), "the offline one isn't");
    Ok(())
}

/// A click with `modifiers` on the node labelled `label`.
fn click_with(e: &mut Editor, label: &str, modifiers: egui::Modifiers) {
    let tree = window(e, vec![]);
    let at = centre(labelled(&tree, label).unwrap_or_else(|| panic!("no {label:?}")));
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    window_held(
        e,
        vec![egui::Event::PointerMoved(at), button(true)],
        modifiers,
    );
    window_held(e, vec![button(false)], modifiers);
    window(e, vec![]);
}

fn press_key(e: &mut Editor, key: egui::Key, modifiers: egui::Modifiers) {
    window_held(e, pressed(key, modifiers), modifiers);
    window(e, vec![]);
}

fn photos_of(e: &mut Editor, name: &str) -> usize {
    e.core
        .library
        .as_mut()
        .unwrap()
        .people_data()
        .people
        .iter()
        .find(|p| p.name == name)
        .map_or(0, |p| p.photos)
}

/// Faces chosen on a person's page, a range with Shift and one more with Cmd, are
/// said not to be them together with Delete, as one step for Undo.
#[test]
fn faces_chosen_on_a_persons_page_are_taken_together() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    ann_named(&mut e);
    click_on(&mut e, "Ann, 5 Photos");
    click_with(&mut e, "Confirmed face 1", egui::Modifiers::NONE);
    click_with(&mut e, "Confirmed face 2", egui::Modifiers::SHIFT);
    click_with(&mut e, "Confirmed face 4", egui::Modifiers::COMMAND);
    press_key(&mut e, egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(photos_of(&mut e, "Ann"), 2);
    let rejected = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .face_rejections()?
        .len();
    assert_eq!(rejected, 3);
    e.sync_undo();
    e.undo();
    assert_eq!(photos_of(&mut e, "Ann"), 5);
    Ok(())
}

/// Every face suggested for a person, chosen with Cmd+A, is confirmed with Return.
#[test]
fn every_suggestion_chosen_is_confirmed_with_return() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    // Grouping's answer to the naming first, which would otherwise replace the
    // suggestions written below when it comes late (as on a slow machine).
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let others: Vec<FaceId> = library
        .people_data()
        .faces
        .iter()
        .filter(|f| f.person.is_none())
        .map(|f| f.id)
        .collect();
    assert_eq!(others.len(), 3);
    library.session.catalog_mut_for_tests().save_face_grouping(
        &FACES.key(),
        &others.iter().copied().collect(),
        &BTreeMap::new(),
        &others.iter().map(|f| (*f, ann)).collect(),
    )?;
    library.people.forget_data_for_tests();
    click_on(&mut e, "Ann, 5 Photos");
    press_key(&mut e, egui::Key::A, egui::Modifiers::COMMAND);
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(photos_of(&mut e, "Ann"), 8);
    e.sync_undo();
    e.undo();
    assert_eq!(photos_of(&mut e, "Ann"), 5);
    Ok(())
}

/// With the People view showing an import alone, Cmd+A chooses only the faces it
/// shows: Return confirms the import's suggestion, not every one of the person's.
#[test]
fn cmd_a_over_an_import_chooses_only_what_it_shows() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (ann, _, _) = ann_named(&mut e);
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let others: Vec<StoredFace> = library
        .people_data()
        .faces
        .iter()
        .filter(|f| f.person.is_none())
        .cloned()
        .collect();
    assert_eq!(others.len(), 3);
    library.session.catalog_mut_for_tests().save_face_grouping(
        &FACES.key(),
        &others.iter().map(|f| f.id).collect(),
        &BTreeMap::new(),
        &others.iter().map(|f| (f.id, ann)).collect(),
    )?;
    library.people.forget_data_for_tests();
    // The last import holds one of the three photos suggested for Ann.
    library.offer_people_for_tests(&[others[0].photo], 1);
    e.library_host().unwrap().name_imported_people();
    click_on(&mut e, "Ann, 5 Photos");
    press_key(&mut e, egui::Key::A, egui::Modifiers::COMMAND);
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(photos_of(&mut e, "Ann"), 6);
    Ok(())
}

/// Unnamed groups chosen with Cmd-click are named together.
#[test]
fn groups_chosen_are_named_together() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    click_with(&mut e, "Unnamed group, 5 Photos", egui::Modifiers::COMMAND);
    click_with(&mut e, "Unnamed group, 3 Photos", egui::Modifiers::COMMAND);
    assert!(
        e.library_ui
            .as_ref()
            .unwrap()
            .people
            .view
            .naming_text()
            .is_none(),
        "chosen, not named one by one"
    );
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 8);
    Ok(())
}

/// Delete All Face Data starts over: the models' failure is forgotten, grouping lets
/// go of the faces it held rather than read the catalog again while finding people is
/// off, the faces' cut-outs go, and turned on again a new grouping reads the faces.
#[test]
fn deleting_face_data_starts_over() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let mut library = e.library_host().unwrap();
    let face = library.people_data().faces[0].clone();
    library.face_crop(&ctx, &face);
    library.fail_people_models("the face models could not be loaded");
    e.delete_face_data()?;
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(library.people_failure(), None);
    assert!(
        library.people.grouping_busy_for_tests().is_none(),
        "grouping kept while off"
    );
    assert!(
        e.library_ui.as_mut().unwrap().people.crops.is_none(),
        "the cut-outs kept"
    );
    library.poll_people(None, false, false);
    assert!(library.people.grouping_busy_for_tests().is_none());
    library.set_finds_people(true)?;
    library.poll_people(None, false, false);
    assert!(
        library.people.grouping_busy_for_tests() == Some(true),
        "the faces aren't read once on again"
    );
    Ok(())
}

/// The menu bar's commands that act on the selection leave the photos the People view
/// hides alone, as their keys do: Export…, Edit In, Merge to HDR and Panorama and Auto
/// Stack are off, and Select All chooses the view's groups rather than the photos
/// behind it. Merge to Panorama's key, given one, does nothing there either.
/// pch #1379 finding 3's aside: a MIDI device's or a control adapter's rating
/// names no photo, so it went to the selection the People view hides. One that
/// names its photo still goes to it.
#[test]
fn a_rating_naming_no_photo_leaves_the_photos_the_people_view_hides() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let library = e.core.library.as_mut().unwrap();
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library.select(Some(ids[0]));
    let rating = |e: &mut Editor| {
        e.core
            .library
            .as_ref()
            .unwrap()
            .photo(ids[0])
            .unwrap()
            .rating
    };
    let before = rating(&mut e);
    assert!(e.command_metadata(Edit::Rating(3), None, false).is_err());
    assert_eq!(rating(&mut e), before, "the hidden photo was rated");
    e.command_metadata(Edit::Rating(3), Some(ids[0]), false)
        .expect("a rating naming its photo");
    assert_eq!(rating(&mut e), 3);
    Ok(())
}

#[test]
fn the_menu_leaves_the_photos_the_people_view_hides() -> Result<()> {
    use crate::platform::menu::Action;
    let (_d, mut e, ctx) = overview_of_groups()?;
    e.onboarding.visible = false;
    // Every photo chosen, as a merge wants.
    let library = e.core.library.as_mut().unwrap();
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library.select_all();
    assert_eq!(library.selected_ids().len(), ids.len());
    for action in [
        Action::Export,
        Action::EditIn,
        Action::MergeHdr,
        Action::MergePano,
        Action::AutoStack,
        Action::ApplyAspectMarker,
        Action::Command("reject"),
        Action::Command("virtual_copy"),
        Action::Command("rotate_left"),
    ] {
        assert!(!e.menu_state(action, &ctx).0, "{action:?} on");
        e.menu_action(action, &ctx);
        assert!(!e.workspace_modal(), "{action:?} opened its window");
    }
    e.core
        .keymap
        .set(
            "merge_panorama",
            &[crate::app::shell::keymap::Chord::parse("Cmd+Alt+M").expect("a chord")],
        )
        .expect("bound");
    press_key(
        &mut e,
        egui::Key::M,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert!(
        !e.workspace_modal(),
        "Merge to Panorama's key opened its window"
    );
    // Select All, chosen from the menu while the view shows: its groups, named
    // together.
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    assert!(e.menu_state(Action::SelectAll, &ctx).0);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1400., 900.),
            )),
            ..Default::default()
        },
        |ui| {
            e.menu_action(Action::SelectAll, ui.ctx());
            e.draw(ui);
        },
    );
    output.textures_delta.clear();
    window(&mut e, vec![]);
    assert_eq!(
        e.core.library.as_ref().unwrap().selected_ids(),
        [ids[0]],
        "the photos behind the view were chosen"
    );
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 8, "the groups weren't chosen");
    Ok(())
}

/// While a folder change writes the catalog on a connection of its own (Synchronize
/// Folder, Add Photo Folder, Import from Another Catalog), finding people neither
/// saves what a scan read nor starts one; once it is over, the scan starts again.
#[test]
fn a_folder_change_holds_finding_people_off() -> Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (d, path, ids) = catalog_of_faces(2, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    e.onboarding.visible = false;
    let models = d.path().join("models");
    std::fs::create_dir(&models)?;
    e.core.faces_model = fake_models(&models);
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().delete_face_data()?;
    library.set_finds_people(true)?;
    let file = library.photo(ids[0]).expect("a photo").path.clone();
    let read = FaceScan {
        photo: ids[0],
        model: FACES.key(),
        identity: crate::storage::Identity::read(&file)?,
        size: (800, 600),
        orientation: Some(1),
        faces: vec![FoundFace {
            bbox: [0.1, 0.1, 0.2, 0.2],
            score: 0.9,
            pixels: 176.,
            landmarks: [[0.1, 0.1]; 5],
            embedding: vector(0, 1),
        }],
    };
    let generation = library.session.generation();
    library.people.scan_found_for_tests(vec![read], generation);
    assert!(e.core.activity.begin_folder_change());
    for _ in 0..3 {
        window(&mut e, vec![]);
        let library = e.core.library.as_ref().unwrap();
        assert!(
            !library.people.scanning_for_tests(),
            "a scan runs during the change"
        );
        assert!(
            library.session.catalog().faces(&FACES.key())?.is_empty(),
            "a scan saved during the change"
        );
    }
    // The change failed, and the catalog stays as it was.
    e.core.activity.finish_dialog();
    window(&mut e, vec![]);
    assert!(
        e.core.library.as_ref().unwrap().people.scanning_for_tests(),
        "not scanning again after the change"
    );
    Ok(())
}

/// Grouping's answer isn't written while a folder change writes the catalog on a
/// connection of its own; it is once the change ends, here as a failed one, which
/// leaves the same Library open. Review round 1, app finding 5.
#[test]
fn grouping_waits_for_a_folder_change() -> Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (_d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    e.onboarding.visible = false;
    settle_grouping(&mut e);
    let grouped = |e: &Editor| -> Result<bool> {
        let catalog = e.core.library.as_ref().unwrap().session.catalog();
        Ok(catalog
            .faces(&FACES.key())?
            .iter()
            .any(|f| f.cluster.is_some()))
    };
    // The groups taken away, so that an answer written shows.
    let library = e.core.library.as_mut().unwrap();
    let known = library
        .session
        .catalog()
        .faces(&FACES.key())?
        .iter()
        .map(|f| f.id)
        .collect();
    library.session.catalog_mut_for_tests().save_face_grouping(
        &FACES.key(),
        &known,
        &Default::default(),
        &Default::default(),
    )?;
    assert!(!grouped(&e)?);
    let library = e.core.library.as_mut().unwrap();
    library.reload_grouping_for_tests();
    assert!(e.core.activity.begin_folder_change());
    let library = e.core.library.as_mut().unwrap();
    library.people.wait_for_grouping_for_tests();
    for _ in 0..3 {
        window(&mut e, vec![]);
        assert!(!grouped(&e)?, "grouping written during the change");
    }
    e.core.activity.finish_dialog();
    window(&mut e, vec![]);
    assert!(grouped(&e)?, "grouping not written after the change");
    Ok(())
}

/// Whether grouping was asked to read every face again and hasn't answered yet.
fn grouping_reads(e: &Editor) -> bool {
    e.core
        .library
        .as_ref()
        .unwrap()
        .people
        .grouping_busy_for_tests()
        == Some(true)
}

/// After Set Copy as Master the faces are the new master's, where the Loupe looks
/// for them; after a folder is removed its photos' faces are gone from the view; and
/// grouping reads every face again each time, rather than keep faces gone as
/// exemplars, until the app quits.
#[test]
fn faces_are_read_again_once_photos_change_masters_or_go() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(3, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let copy = library.create_virtual_copy(ids[0])?.value;
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    assert!(library.people_data().by_photo.contains_key(&ids[0]));
    library.set_copy_as_master(copy)?;
    assert!(
        library.people_data().by_photo.contains_key(&copy),
        "the faces are still the old master's"
    );
    assert!(grouping_reads(&e), "grouping isn't read again");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let folders: std::collections::HashSet<_> =
        library.session.photos().iter().map(|p| p.folder).collect();
    library.remove_folders(&folders, "photos", None)?;
    assert!(
        library.people_data().faces.is_empty(),
        "the faces of photos removed still show"
    );
    assert!(grouping_reads(&e), "grouping holds the faces removed");
    Ok(())
}

/// A person's keyword deleted, or put back, changes who the person's faces are: the
/// view reads them again and grouping reads every face again.
#[test]
fn deleting_a_persons_keyword_regroups() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
    library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let keyword = library.people_data().people[0].keyword;
    library.edit_keyword_list(
        crate::catalog_session::KeywordListEdit::Delete(vec![keyword]),
        "Delete Keyword",
    );
    assert!(!library.people.data_read_for_tests());
    assert!(grouping_reads(&e), "grouping isn't read again");
    Ok(())
}

/// With finding people turned off (not deleted), nothing has grouping read every
/// face: an answer would never be read while off. Turned on again, grouping reads
/// them once. Review round 1, app finding 2.
#[test]
fn grouping_rests_while_finding_people_is_off() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_finds_people(false)?;
    library.edit_keyword_list(
        crate::catalog_session::KeywordListEdit::Create {
            name: "Holiday".into(),
            parent: None,
        },
        "New Keyword",
    );
    library.poll_people(None, false, false);
    assert!(!grouping_reads(&e), "grouping reads every face while off");
    let library = e.core.library.as_mut().unwrap();
    library.set_finds_people(true)?;
    library.poll_people(None, false, false);
    assert!(
        grouping_reads(&e),
        "grouping doesn't read the faces once on"
    );
    assert_eq!(
        e.core.library.as_ref().unwrap().people.restarts_for_tests(),
        0
    );
    Ok(())
}

/// Grouping reads every face again only after a change that can change which faces
/// there are or whose they are: not after a keyword edit that leaves people as they
/// were (a keyword made, renamed or deleted, a person renamed), nor a virtual copy;
/// a person's keyword deleted and put back with Undo, Set Copy as Master and photos
/// removed still do. Review round 1, app finding 3.
#[test]
fn grouping_reads_every_face_only_when_people_or_faces_change() -> Result<()> {
    use crate::catalog_session::KeywordListEdit;
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library.people_data().faces.iter().map(|f| f.id).collect();
    library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
    grouping_idle(&mut e);
    let keyword_named = |e: &Editor, name: &str| {
        e.core
            .library
            .as_ref()
            .unwrap()
            .session
            .keywords()
            .iter()
            .find(|k| k.name == name)
            .map(|k| k.id)
            .unwrap()
    };
    for what in [
        "a keyword made",
        "a keyword renamed",
        "a person renamed",
        "a keyword deleted",
    ] {
        let edit = match what {
            "a keyword made" => KeywordListEdit::Create {
                name: "Holiday".into(),
                parent: None,
            },
            "a keyword renamed" => KeywordListEdit::Rename {
                id: keyword_named(&e, "Holiday"),
                name: "Trip".into(),
            },
            "a person renamed" => KeywordListEdit::Rename {
                id: keyword_named(&e, "Ann"),
                name: "Anna".into(),
            },
            _ => KeywordListEdit::Delete(vec![keyword_named(&e, "Trip")]),
        };
        e.core
            .library
            .as_mut()
            .unwrap()
            .edit_keyword_list(edit, what);
        assert!(!grouping_reads(&e), "{what}: grouping reads every face");
    }
    let library = e.core.library.as_mut().unwrap();
    library.take_keyword_done();
    let copy = library.create_virtual_copy(ids[0])?.value;
    assert!(
        !grouping_reads(&e),
        "a copy made: grouping reads every face"
    );
    // A person's keyword deleted, and put back.
    let anna = keyword_named(&e, "Anna");
    let library = e.core.library.as_mut().unwrap();
    library.edit_keyword_list(KeywordListEdit::Delete(vec![anna]), "Delete Keyword");
    assert!(grouping_reads(&e), "a person's keyword deleted");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let deleted = library.take_keyword_done().pop().expect("an undo step");
    library.restore_keywords(&deleted.change.before, &deleted.change.after)?;
    assert!(grouping_reads(&e), "a person's keyword put back");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.set_copy_as_master(copy)?;
    assert!(grouping_reads(&e), "Set Copy as Master");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let folders: std::collections::HashSet<_> =
        library.session.photos().iter().map(|p| p.folder).collect();
    library.remove_folders(&folders, "photos", None)?;
    assert!(grouping_reads(&e), "photos removed");
    Ok(())
}

/// A photo scanned this session whose file changes, and is checksummed again, is
/// scanned again in the same session; one that then can't be read waits as before
/// rather than be tried on every frame.
#[test]
fn a_photo_whose_file_changed_is_scanned_again() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, ids) = catalog_of_faces(2, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    let library = e.core.library.as_mut().unwrap();
    library.wait_for_availability();
    let checksummed = |library: &mut LibraryCore| {
        library.start_checksums();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while library.session.reading_checksums() {
            assert!(std::time::Instant::now() < deadline, "never checksummed");
            std::thread::sleep(std::time::Duration::from_millis(5));
            library.poll_checksums();
        }
        library.poll_checksums();
    };
    checksummed(library);
    assert!(
        library.people_todo_for_tests().is_empty(),
        "scanned already"
    );
    // Scanned this session, then changed (another application saving it).
    library.people.tried_for_tests(ids.iter().copied());
    let file = library.photo(ids[0]).expect("a photo").path.clone();
    let (image, _) = face_photo(3, 0.5, 0.5, 200.);
    image.save(&file)?;
    checksummed(library);
    let todo: Vec<PhotoId> = library
        .people_todo_for_tests()
        .iter()
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(todo, [ids[0]], "the changed file isn't scanned again");
    // It can't be read now: it waits for the next online check.
    let generation = library.session.generation();
    library
        .people
        .scan_skipped_for_tests(vec![ids[0]], generation);
    library.poll_people(None, false, false);
    assert!(
        library.people_todo_for_tests().is_empty(),
        "tried again at once"
    );
    Ok(())
}

/// Renaming a person past another changes the order people are listed in, not who
/// they are: grouping doesn't read every face again. Review round 2, app finding 1.
#[test]
fn a_rename_that_reorders_people_doesnt_regroup() -> Result<()> {
    use crate::catalog_session::KeywordListEdit;
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(8, |i| usize::from(i >= 4))?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces = library.people_data().faces.clone();
    let first: Vec<FaceId> = faces.iter().take(2).map(|f| f.id).collect();
    let last: Vec<FaceId> = faces.iter().rev().take(2).map(|f| f.id).collect();
    library.change_people(PeopleEdit::Name(first, "Ann".into()), "Name Ann");
    library.change_people(PeopleEdit::Name(last, "Bob".into()), "Name Bob");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let ann = library
        .session
        .keywords()
        .iter()
        .find(|k| k.name == "Ann")
        .expect("Ann's keyword")
        .id;
    library.edit_keyword_list(
        KeywordListEdit::Rename {
            id: ann,
            name: "Zed".into(),
        },
        "Rename",
    );
    assert!(!grouping_reads(&e), "a rename past Bob regrouped");
    Ok(())
}

/// Faces removed without the Library being told (its catalog read failed, or
/// another connection removed them) are not taken for what grouping holds by the
/// next change it is sent: the next read of the catalog still has grouping read
/// every face. Review round 2, app finding 2.
#[test]
fn faces_removed_untold_are_regrouped_at_the_next_read() -> Result<()> {
    let ctx = egui::Context::default();
    let (d, path, _) = catalog_of_faces(6, |i| usize::from(i >= 3))?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let more = d.path().join("more");
    std::fs::create_dir(&more)?;
    let mut other = crate::catalog::Catalog::open(&path)?;
    for i in 0..2 {
        let (image, _) = face_photo(0, 0.4, 0.45, 220.);
        image.save(more.join(format!("more-{i}.jpg")))?;
    }
    other.add_folder(&more)?;
    let added: Vec<_> = other
        .photos()?
        .into_iter()
        .filter(|p| p.filename.starts_with("more-"))
        .collect();
    let mut scans = Vec::new();
    for (i, p) in added.iter().enumerate() {
        scans.push(FaceScan {
            photo: p.id,
            model: FACES.key(),
            identity: crate::storage::Identity::read(&p.path)?,
            size: (800, 600),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: [0.4, 0.4, 0.2, 0.2],
                score: 0.95,
                pixels: 176.,
                landmarks: [[0.4, 0.4]; 5],
                embedding: vector(0, 10 + i),
            }],
        });
    }
    other.save_face_scans(&scans)?;
    let folder = added[0].folder;
    let library = e.core.library.as_mut().unwrap();
    library.reread_after(&[], &[])?;
    assert!(grouping_reads(&e));
    grouping_idle(&mut e);
    // Removed on another connection, the Library not told.
    other.remove_folders(&[folder])?;
    drop(other);
    let library = e.core.library.as_mut().unwrap();
    let face = library.session.catalog().faces(&FACES.key())?[0].id;
    library.change_people(PeopleEdit::Name(vec![face], "Ann".into()), "Name Ann");
    grouping_idle(&mut e);
    let library = e.core.library.as_mut().unwrap();
    library.reread_after(&[], &[])?;
    assert!(grouping_reads(&e), "grouping holds the faces removed");
    Ok(())
}

/// Faces a person's change touched that can't be read back aren't taken for gone,
/// which would leave them out of grouping until something else had it read every
/// face: grouping reads every face again at once, as after a scan whose faces can't
/// be read back.
#[test]
fn faces_a_change_cannot_read_back_have_grouping_read_every_face() -> Result<()> {
    let ctx = egui::Context::default();
    let (_d, path, _) = catalog_of_faces(4, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    settle_grouping(&mut e);
    let library = e.core.library.as_mut().unwrap();
    let faces: Vec<FaceId> = library
        .people_data()
        .faces
        .iter()
        .take(2)
        .map(|f| f.id)
        .collect();
    let loads = library.people.grouping_loads_for_tests().expect("grouping");
    library.people.fail_face_reads = true;
    library.change_people(PeopleEdit::Name(faces, "Ann".into()), "Name Ann");
    assert_eq!(
        library.people.grouping_loads_for_tests().expect("grouping"),
        loads + 1,
        "grouping went on without the faces it couldn't read back"
    );
    Ok(())
}

/// The sidebar's Export… button leaves the photos the People view hides, as the menu
/// bar's Export… and its key do: it is off, and a click on it opens no window.
#[test]
fn the_sidebars_export_leaves_the_photos_the_people_view_hides() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    e.onboarding.visible = false;
    let library = e.core.library.as_mut().unwrap();
    library.select_all();
    assert!(!library.selected_ids().is_empty());
    let tree = window(&mut e, vec![]);
    let export = labelled(&tree, "Export…").expect("the sidebar's Export…");
    assert!(export.is_disabled(), "Export… is on");
    click_on(&mut e, "Export…");
    assert!(!e.workspace_modal(), "Export… opened its window");
    Ok(())
}

/// One face of the 3-photo group and the group, as grouping wrote them.
fn face_of_smaller_group(e: &mut Editor) -> (FaceId, i64) {
    let library = e.core.library.as_mut().unwrap();
    let faces = &library.people_data().faces;
    let mut sizes = BTreeMap::new();
    for f in faces.iter().filter(|f| f.person.is_none()) {
        if let Some(g) = f.cluster {
            *sizes.entry(g).or_insert(0) += 1;
        }
    }
    let group = *sizes
        .iter()
        .find(|(_, n)| **n == 3)
        .expect("a group of 3")
        .0;
    let face = faces.iter().find(|f| f.cluster == Some(group)).unwrap().id;
    (face, group)
}

/// Grouping, in the background, puts `face` in `group` (none: in no group).
fn regroup(e: &mut Editor, face: FaceId, group: Option<i64>) -> Result<()> {
    grouping_idle(e);
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().save_face_grouping(
        &FACES.key(),
        &[face].into_iter().collect(),
        &group.map(|g| (face, g)).into_iter().collect(),
        &BTreeMap::new(),
    )?;
    library.people.forget_data_for_tests();
    window(e, vec![]);
    Ok(())
}

/// Whether `face` is confirmed as someone.
fn confirmed(e: &mut Editor, face: FaceId) -> bool {
    let library = e.core.library.as_mut().unwrap();
    library
        .people_data()
        .faces
        .iter()
        .any(|f| f.id == face && f.state == FaceState::Confirmed)
}

/// A face grouping puts in a group while its name is typed isn't named with it: the
/// name goes to the faces the field was opened for.
#[test]
fn a_face_that_joins_a_group_being_named_is_not_named() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (face, group) = face_of_smaller_group(&mut e);
    regroup(&mut e, face, None)?;
    click_on(&mut e, "Unnamed group, 2 Photos");
    window(&mut e, vec![egui::Event::Text("Ann".into())]);
    regroup(&mut e, face, Some(group))?;
    window(&mut e, pressed(egui::Key::Enter, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 2);
    assert!(!confirmed(&mut e, face), "the face that joined was named");
    Ok(())
}

/// The groups chosen are named with the faces they had when their field was opened.
#[test]
fn a_face_that_joins_groups_being_named_together_is_not_named() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (face, group) = face_of_smaller_group(&mut e);
    regroup(&mut e, face, None)?;
    click_with(&mut e, "Unnamed group, 5 Photos", egui::Modifiers::COMMAND);
    click_with(&mut e, "Unnamed group, 2 Photos", egui::Modifiers::COMMAND);
    press_key(&mut e, egui::Key::Enter, egui::Modifiers::NONE);
    window(&mut e, vec![egui::Event::Text("Ann".into())]);
    regroup(&mut e, face, Some(group))?;
    window(&mut e, pressed(egui::Key::Enter, egui::Modifiers::NONE));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 7);
    assert!(!confirmed(&mut e, face), "the face that joined was named");
    Ok(())
}

/// Opened with Name…, the field for the groups chosen names the faces they had when the
/// button was clicked: one grouping adds before the field is first drawn stays unnamed.
#[test]
fn a_face_that_joins_groups_after_name_is_clicked_is_not_named() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (face, group) = face_of_smaller_group(&mut e);
    regroup(&mut e, face, None)?;
    click_with(&mut e, "Unnamed group, 5 Photos", egui::Modifiers::COMMAND);
    click_with(&mut e, "Unnamed group, 2 Photos", egui::Modifiers::COMMAND);
    let tree = window(&mut e, vec![]);
    let [down, up] = press_and_release(centre(labelled(&tree, "Name…").expect("Name…")));
    window(&mut e, down);
    // Clicked, and grouping answers before the field is first drawn.
    window(&mut e, up);
    regroup(&mut e, face, Some(group))?;
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 7);
    assert!(!confirmed(&mut e, face), "the face that joined was named");
    Ok(())
}

/// Opened with Return, the field names the faces the groups chosen had when it was
/// pressed.
#[test]
fn a_face_that_joins_groups_after_return_opens_their_field_is_not_named() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (face, group) = face_of_smaller_group(&mut e);
    regroup(&mut e, face, None)?;
    click_with(&mut e, "Unnamed group, 5 Photos", egui::Modifiers::COMMAND);
    click_with(&mut e, "Unnamed group, 2 Photos", egui::Modifiers::COMMAND);
    window(&mut e, pressed(egui::Key::Enter, egui::Modifiers::NONE));
    regroup(&mut e, face, Some(group))?;
    window(&mut e, typed("Ann", egui::Key::Enter));
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 7);
    assert!(!confirmed(&mut e, face), "the face that joined was named");
    Ok(())
}

/// A group dropped on a person gives them the faces it had when the drag started: one
/// grouping put in it meanwhile stays unnamed.
#[test]
fn a_face_that_joins_a_group_being_dragged_is_not_given() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    click_on(&mut e, "Unnamed group, 5 Photos");
    window(&mut e, typed("Ann", egui::Key::Enter));
    let (face, group) = face_of_smaller_group(&mut e);
    regroup(&mut e, face, None)?;
    let tree = window(&mut e, vec![]);
    let from = centre(labelled(&tree, "Unnamed group, 2 Photos").expect("group"));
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
    for step in 1..=5 {
        let at = from + (to - from) * (step as f32 / 10.);
        window(&mut e, vec![egui::Event::PointerMoved(at)]);
    }
    regroup(&mut e, face, Some(group))?;
    for step in 6..=10 {
        let at = from + (to - from) * (step as f32 / 10.);
        window(&mut e, vec![egui::Event::PointerMoved(at)]);
    }
    window(&mut e, vec![button(to, false)]);
    window(&mut e, vec![]);
    assert_eq!(photos_of(&mut e, "Ann"), 7);
    assert!(!confirmed(&mut e, face), "the face that joined was given");
    Ok(())
}

/// Faces found that make no group yet aren't said to be no faces at all: the Loupe
/// shows them.
#[test]
fn faces_in_no_group_are_not_said_to_be_none() -> Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let (_d, path, _) = catalog_of_faces(1, |_| 0)?;
    let mut e = editor_of(&path, &ctx)?;
    grouping_idle(&mut e);
    e.library_host().unwrap().open_people();
    let tree = window(&mut e, vec![]);
    assert!(labelled(&tree, "No faces found yet.").is_none());
    assert!(
        labelled(
            &tree,
            "No groups yet. Faces are grouped once a few of one person are found."
        )
        .is_some()
    );
    Ok(())
}

/// A name under a face in the Loupe is placed whole where it fits, and shortened only
/// when it is wider than the Loupe: it isn't cut off at the window's edge.
#[test]
fn a_long_name_in_the_loupe_stays_in_it() -> Result<()> {
    let (_d, mut e, _ctx) = overview_of_groups()?;
    let (_, face, photo) = ann_named(&mut e);
    let long = ["Annabelle"; 24].join(" ");
    let library = e.core.library.as_mut().unwrap();
    library
        .session
        .catalog_mut_for_tests()
        .name_faces(&[face], &long)?;
    library.people.forget_data_for_tests();
    e.library_host().unwrap().close_people_view();
    loupe_on(&mut e, photo, &long);
    let tree = window(&mut e, vec![]);
    let chip = labelled(&tree, &long).unwrap().bounds().expect("placed");
    assert!(
        chip.x0 >= 0. && chip.x1 <= 1400.,
        "the name runs off: {chip:?}"
    );
    Ok(())
}

/// A catalog of one 800 × 600 JPEG with two faces scanned, finding people on: a
/// large one on the right, turned to the photo's left, the nose near its left
/// eye, so its right eye (at 0.6, 0.4) is the nearer; and a small one on the
/// left, turned the other way (its nearer eye at 0.17, 0.35).
fn catalog_of_two_faces() -> Result<(tempfile::TempDir, std::path::PathBuf, PhotoId)> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let file = photos.join("two.jpg");
    face_photo(0, 0.5, 0.5, 220.).0.save(&file)?;
    let path = d.path().join("people.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    let id = catalog.photos()?[0].id;
    // Turned to the photo's left, the nose near the left eye: its right eye is
    // the nearer. The small face on the left is turned the other way.
    let face = |bbox, landmarks, n| FoundFace {
        bbox,
        score: 0.95,
        pixels: 100.,
        landmarks,
        embedding: vector(n, n),
    };
    let tail = [[0.5, 0.6], [0.6, 0.6]];
    let large = face(
        [0.55, 0.3, 0.2, 0.3],
        [[0.6, 0.4], [0.7, 0.4], [0.68, 0.47], tail[0], tail[1]],
        0,
    );
    let small = face(
        [0.1, 0.3, 0.1, 0.13],
        [[0.12, 0.35], [0.17, 0.35], [0.13, 0.4], tail[0], tail[1]],
        1,
    );
    catalog.set_finds_people(true)?;
    catalog.save_face_scans(&[FaceScan {
        photo: id,
        model: FACES.key(),
        identity: crate::storage::Identity::read(&file)?,
        size: (800, 600),
        orientation: Some(1),
        faces: vec![large, small],
    }])?;
    Ok((d, path, id))
}

/// Track Eyes shows the eye nearer the camera of each face found in a photo, left
/// to right, its main subject (the larger face) first shown; only while finding
/// people is on.
#[test]
fn the_magnifier_tracks_the_nearer_eye_of_each_face() -> Result<()> {
    use crate::app::view::magnifier::Eyes;
    let (_d, path, id) = catalog_of_two_faces()?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx)?;
    let shown = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
    let as_found = Shows::AsFound;
    assert_eq!(
        library.library_magnifier_eyes(false, id, shown, as_found),
        Eyes::Unread
    );
    let Eyes::Found { at, main, .. } = library.library_magnifier_eyes(true, id, shown, as_found)
    else {
        panic!("eyes found");
    };
    let eyes: Vec<_> = at.iter().map(|e| e.at).collect();
    assert_eq!(eyes, vec![[0.17, 0.35], [0.6, 0.4]]);
    // Each with its face's width, which the loupe fits its level to: the
    // Library's own view shows the whole frame, so as its box is wide.
    for (eye, width) in at.iter().zip([0.1, 0.2]) {
        assert!((eye.face - width).abs() < 1e-5, "{eye:?}");
    }
    assert_eq!(main, 1, "the larger face first");
    library.session.photos_mut_for_tests()[0].orientation = crate::lr_develop::orientation("BA");
    assert!(matches!(
        library.library_magnifier_eyes(true, id, shown, as_found),
        Eyes::Missing(_)
    ));
    // Where the view has nothing to place them on, it says why.
    let offline = Shows::Unplaced("Offline: eyes need the original");
    assert_eq!(
        library.library_magnifier_eyes(true, id, shown, offline),
        Eyes::Missing("Offline: eyes need the original")
    );
    library.set_finds_people(false)?;
    assert_eq!(
        library.library_magnifier_eyes(true, id, shown, as_found),
        Eyes::Off
    );
    Ok(())
}

/// Saves `recipe` as photo `id`'s edit, and gives the identity its stored
/// renders are named by, as the Library's views look them up.
fn edit_photo(
    e: &mut Editor,
    id: PhotoId,
    recipe: &crate::model::recipe::Recipe,
) -> Result<String> {
    let library = e.core.library.as_mut().unwrap();
    let file = library.photo(id).unwrap().path.clone();
    library.session.save_edit(
        id,
        &file,
        &crate::storage::Identity::read(&file)?,
        recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    let Some(Ok(found)) = e.look_up_one_to_one(id, 0) else {
        panic!("its edit is read");
    };
    Ok(found.identity)
}

/// What Track Eyes shows over a stored render named `identity` of photo `id`,
/// drawn at `shown`, once its edit's geometry is worked out: the editor
/// captures the edit each frame, as it does in the app.
fn eyes_over_render(
    e: &mut Editor,
    id: PhotoId,
    shown: egui::Rect,
    identity: &str,
) -> crate::app::view::magnifier::Eyes {
    use crate::app::view::magnifier::Eyes;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let eyes = e.library_host().unwrap().library_magnifier_eyes(
            true,
            id,
            shown,
            Shows::Rendered(identity),
        );
        if eyes != Eyes::Placing || std::time::Instant::now() > deadline {
            return eyes;
        }
        e.place_faces();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Edited, a photo's eyes are placed through its edit where the Library shows
/// a stored render of it (the grid, Survey, the filmstrip, Compare): turned a
/// quarter and cropped to the lower half of the turned photo, the large face's
/// nearer eye is where the render shows it, the face as wide as the render
/// shows it, and the small face is cropped away. A RAW's camera preview
/// standing in for the render, turned and cropped alike, places it there too.
/// Until the edit is worked out, the loupe waits.
#[test]
fn the_magnifier_places_eyes_through_the_edit() -> Result<()> {
    use crate::app::view::magnifier::Eyes;
    let (_d, path, id) = catalog_of_two_faces()?;
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.,
        rotation: 1,
        crop: [0., 0.5, 1., 1.],
        ..Default::default()
    };
    let identity = edit_photo(&mut e, id, &recipe)?;
    // The render: 600 × 400 pixels, the turned photo's lower half.
    let shown = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.));
    assert_eq!(
        e.library_host().unwrap().library_magnifier_eyes(
            true,
            id,
            shown,
            Shows::Rendered(&identity)
        ),
        Eyes::Placing
    );
    let check = |eyes: Eyes| {
        let Eyes::Found { at, main, .. } = eyes else {
            panic!("eyes found: {eyes:?}");
        };
        assert_eq!((at.len(), main), (1, 0), "the small face is cropped away");
        let [x, y] = at[0].at;
        assert!(
            (x - 0.6).abs() < 1e-3 && (y - 0.2).abs() < 1e-3,
            "{:?}",
            at[0]
        );
        // 160 pixels of the photo's 800 across, of the render's 600.
        assert!((at[0].face - 160. / 600.).abs() < 1e-3, "{:?}", at[0]);
    };
    check(eyes_over_render(&mut e, id, shown, &identity));
    let framing = crate::app::library::compare::Framing::of(&recipe);
    check(e.library_host().unwrap().library_magnifier_eyes(
        true,
        id,
        shown,
        Shows::Framed(framing),
    ));
    Ok(())
}

/// A render's eyes are placed through the edit it was rendered from: once the
/// edit changes, the render named by the edit before is never worked out from
/// the new one. An edit whose Upright waits to be measured on the photo's
/// pixels isn't placed, and the loupe says why.
#[test]
fn the_magnifier_places_eyes_only_through_the_edit_rendered() -> Result<()> {
    use super::placing::NOT_MEASURED;
    use crate::app::view::magnifier::Eyes;
    let (_d, path, id) = catalog_of_two_faces()?;
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    let shown = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
    let before = edit_photo(
        &mut e,
        id,
        &crate::model::recipe::Recipe {
            exposure: 1.,
            ..Default::default()
        },
    )?;
    let mut upright = crate::model::recipe::Recipe::default();
    upright.upright.mode = crate::model::transform::UprightMode::Vertical;
    let now = edit_photo(&mut e, id, &upright)?;
    assert_ne!(before, now);
    // A stale cached 1:1 lookup for the older identity is dropped when
    // place_faces sees the photo's edit has moved on.
    e.library_host().unwrap().set_hover_one_to_one(
        id,
        crate::app::library::compare::OneToOne {
            stamp: 0,
            path,
            identity: before.clone(),
            stored: true,
            standard: false,
            framing: None,
            dimensions: None,
        },
    );
    for _ in 0..20 {
        assert_eq!(
            e.library_host().unwrap().library_magnifier_eyes(
                true,
                id,
                shown,
                Shows::Rendered(&before)
            ),
            Eyes::Placing,
            "a render of an edit since changed isn't worked out"
        );
        e.place_faces();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        e.library_host()
            .unwrap()
            .ui
            .hover_lens
            .found_photo()
            .is_none(),
        "stale 1:1 lookup is invalidated so the view resolves the current edit"
    );
    assert_eq!(
        eyes_over_render(&mut e, id, shown, &now),
        Eyes::Missing(NOT_MEASURED)
    );
    Ok(())
}

/// On an online stored-preview Loupe photo, Track Eyes must wait for the
/// Loupe's own preview (or an edited thumbnail) instead of placing edited-crop
/// eye coordinates onto an uncropped grid fallback thumbnail.
#[test]
fn online_stored_loupe_track_eyes_waits_for_own_preview_before_placing() -> Result<()> {
    use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews, Stamp};
    let (d, path, id) = catalog_of_two_faces()?;
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;

    // Seed the grid thumbnail cache with the unedited frame before applying a
    // cropped, rotated edit so `fit` has an uncropped fallback texture while
    // `has_edited_thumbnail(id)` is false.
    let draw = |e: &mut Editor| -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let ctx = e.context.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        texts
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let _ = draw(&mut e);
        let ready = e
            .library_host_ref()
            .and_then(|l| {
                let p = l.photo(id)?;
                l.texture(p).map(|_| ())
            })
            .is_some();
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grid thumbnail never loaded"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let recipe = crate::model::recipe::Recipe {
        exposure: 1.,
        rotation: 1,
        ..Default::default()
    };
    let identity = edit_photo(&mut e, id, &recipe)?;
    // Warm `Placing` beforehand so edited eye coordinates for both faces are
    // already cached; the only guard against misplacing them onto the unrotated
    // fallback is the Loupe's own-preview check.
    let shown = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.));
    assert!(matches!(
        eyes_over_render(&mut e, id, shown, &identity),
        crate::app::view::magnifier::Eyes::Found { ref at, .. } if at.len() == 2
    ));

    // Store current Standard and 1:1 previews for the edit in a fresh cache.
    let cache_path = d.path().join("previews.sqlite3");
    let photo_path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone();
    let stamp = Stamp::read(&photo_path)?;
    let mut cache = PreviewCache::open(&cache_path)?;
    cache.store_sized(
        &photo_path,
        &identity,
        PreviewKind::Standard,
        &stamp,
        2048,
        &image::RgbImage::from_pixel(300, 400, image::Rgb([180, 180, 180])),
    )?;
    cache.store_sized(
        &photo_path,
        &identity,
        PreviewKind::OneToOne,
        &stamp,
        0,
        &image::RgbImage::from_pixel(600, 800, image::Rgb([160, 160, 160])),
    )?;
    e.core.preview_builds.previews = Previews::new(cache_path.clone());
    e.library_ui
        .as_mut()
        .unwrap()
        .set_loupe_previews_for_tests(e.core.wake.clone(), Previews::new(cache_path));

    {
        let mut library = e.library_host().unwrap();
        assert!(!library.has_edited_thumbnail(id));
        library.select(Some(id));
        library.open_loupe();
    }
    e.view.magnifier.on = true;
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Eyes);

    // While reads are suspended, `own` stays false and only the unrotated grid
    // fallback is drawn: Track Eyes must wait (`Eyes::Placing`), neither
    // placing the edited eye coordinates ("1 of 2" / "2 of 2") nor showing a
    // missing-eyes error tab.
    e.core.library.as_mut().unwrap().reads_suspended = true;
    let texts = draw(&mut e);
    assert!(!e.library_ui.as_ref().unwrap().loupe_lens_loaded_for_tests());
    assert!(
        !texts
            .iter()
            .any(|t| t == "1 of 2" || t == "2 of 2" || t.contains("Eyes")),
        "Track Eyes must wait cleanly without placing or flashing an error tab: {texts:?}"
    );

    // Once reads resume and the Loupe's own stored preview loads, Track Eyes
    // places the edited eyes ("1 of 2" / "2 of 2") and loads the 1:1 lens.
    e.core.library.as_mut().unwrap().reads_suspended = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let texts = loop {
        let texts = draw(&mut e);
        let ready = e
            .library_host_ref()
            .and_then(|l| l.loupe_texture_size_for_tests())
            .is_some()
            && e.library_ui
                .as_ref()
                .is_some_and(|ui| ui.loupe_lens_loaded_for_tests());
        if ready {
            break texts;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Track Eyes never loaded 1:1 lens after stored preview arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(
        texts.iter().any(|t| t == "1 of 2" || t == "2 of 2"),
        "Track Eyes must place the edited faces once the stored preview loads: {texts:?}"
    );
    Ok(())
}

/// Stepping onto a stored 1:1 photo while zoomed in and before any texture is
/// uploaded must keep Track Eyes waiting (`Eyes::Placing`), never flashing
/// "Finding people is off".
#[test]
fn online_stored_loupe_zoomed_track_eyes_never_flashes_finding_people_off() -> Result<()> {
    use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews, Stamp};
    let (d, path, id) = catalog_of_two_faces()?;
    let ctx = egui::Context::default();
    let mut e = editor_of(&path, &ctx)?;
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;

    let recipe = crate::model::recipe::Recipe {
        exposure: 1.,
        rotation: 1,
        ..Default::default()
    };
    let identity = edit_photo(&mut e, id, &recipe)?;
    let cache_path = d.path().join("previews.sqlite3");
    let photo_path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone();
    let stamp = Stamp::read(&photo_path)?;
    let mut cache = PreviewCache::open(&cache_path)?;
    cache.store_sized(
        &photo_path,
        &identity,
        PreviewKind::Standard,
        &stamp,
        2048,
        &image::RgbImage::from_pixel(300, 400, image::Rgb([180, 180, 180])),
    )?;
    cache.store_sized(
        &photo_path,
        &identity,
        PreviewKind::OneToOne,
        &stamp,
        0,
        &image::RgbImage::from_pixel(600, 800, image::Rgb([160, 160, 160])),
    )?;
    e.core.preview_builds.previews = Previews::new(cache_path.clone());
    e.library_ui
        .as_mut()
        .unwrap()
        .set_loupe_previews_for_tests(e.core.wake.clone(), Previews::new(cache_path));

    {
        let mut library = e.library_host().unwrap();
        library.select(Some(id));
        library.open_loupe();
    }
    e.view.zoom.on = true;
    e.view.zoom.level = 1.0;
    e.view.magnifier.on = true;
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Eyes);
    e.core.library.as_mut().unwrap().reads_suspended = true;

    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1200., 800.),
            )),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    let mut texts = Vec::new();
    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut texts);
    }
    assert!(
        !texts.iter().any(|t| t.contains("Finding people is off")),
        "Track Eyes must not flash 'Finding people is off' while texture loads: {texts:?}"
    );
    Ok(())
}
