//! Editor tests of the Looks tab: drawn through its frames inside an edit frame,
//! as the app draws it, with the UI's clock given.
use crate::app::*;
use crate::camera_profiles::CameraProfile;
use std::sync::Arc;

/// An editor with a decoded photo and the built-in profiles and looks, the Looks
/// tab chosen and its tiles never rendering: the worker is stopped.
fn editor() -> (egui::Context, Editor) {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let (mut editor, image) =
        crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let _ = editor.core.look_thumbnails.stop();
    let listed = crate::camera_profiles::listed_from(&[], &image.metadata);
    editor.core.document.profiles = listed.profiles;
    editor.core.document.profile_groups = listed.groups;
    editor.core.panels.develop_tab = crate::app::shell::panels::DevelopTab::Looks;
    (ctx, editor)
}

/// One frame of the tab, 245 by 600 points, at `time` seconds, inside an edit
/// frame as the app draws it; the tiles swept after.
fn frame(
    ctx: &egui::Context,
    editor: &mut Editor,
    time: f64,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(245., 600.),
            )),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| {
            editor.ensure_aspect_read();
            ui.allocate_ui(egui::vec2(245., 600.), |ui| editor.looks_ui(ui));
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

fn node(tree: &egui::accesskit::TreeUpdate, label: &str) -> egui::accesskit::Node {
    crate::app::testing::labelled(tree, label)
        .unwrap_or_else(|| panic!("no {label}"))
        .clone()
}

/// Clicks the control named `label`.
fn click(ctx: &egui::Context, editor: &mut Editor, time: f64, label: &str) {
    let tree = frame(ctx, editor, time, vec![]);
    let [down, up] =
        crate::app::testing::press_and_release(crate::app::testing::centre(&node(&tree, label)));
    frame(ctx, editor, time, down);
    frame(ctx, editor, time, up);
}

/// The Fuji-ish group's looks as the tab titles them, in order.
fn fuji(editor: &Editor) -> Vec<(String, Arc<CameraProfile>)> {
    let layout = crate::app::develop::panels::inspector::profile_menu::layout(
        &editor.core.document.profiles,
        &editor.core.document.profile_groups,
        &editor.core.profile_menu,
    );
    let (_, sections) = layout
        .groups
        .into_iter()
        .find(|(g, _)| g == crate::camera_profiles::film_looks::GROUP)
        .expect("the Fuji-ish group");
    sections
        .into_iter()
        .flat_map(|(_, items)| items)
        .map(|(title, p)| (title, p.clone()))
        .collect()
}

/// A click on a tile chooses its profile as the Profile menu does: one History
/// step named for the profile, at 100%.
#[test]
fn clicking_a_look_applies_it_as_one_step() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(1);
    editor.core.document.edit.setup_mut().profile_amount = 0.5;
    click(
        &ctx,
        &mut editor,
        0.,
        crate::camera_profiles::film_looks::GROUP,
    );
    click(&ctx, &mut editor, 0.1, &title);
    let r = editor.core.document.edit.recipe();
    assert_eq!(r.profile.as_ref(), Some(&look));
    assert_eq!(r.profile_amount, 1.);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 1);
    assert_eq!(steps[0].name, "Profile");
}

/// Resting on a tile shows the photo with its profile; leaving shows the edit.
#[test]
fn hovering_a_look_previews_it_and_leaving_ends_it() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(0);
    click(
        &ctx,
        &mut editor,
        0.,
        crate::camera_profiles::film_looks::GROUP,
    );
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    let at = crate::app::testing::centre(&node(&tree, &title));
    frame(&ctx, &mut editor, 0.2, vec![egui::Event::PointerMoved(at)]);
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    frame(&ctx, &mut editor, 0.6, vec![]);
    assert_eq!(editor.settings_on_screen().profile.as_ref(), Some(&look));
    assert_ne!(
        editor.core.document.edit.recipe().profile.as_ref(),
        Some(&look)
    );
    // Onto the tab's caption, away from every tile.
    let away = egui::pos2(40., 8.);
    frame(
        &ctx,
        &mut editor,
        0.7,
        vec![egui::Event::PointerMoved(away)],
    );
    assert_eq!(
        editor.settings_on_screen().profile,
        editor.core.document.edit.recipe().profile
    );
}

/// A tile's star keeps its profile as a favorite, as Manage Profiles' does.
#[test]
fn starring_a_look_saves_it_as_a_favorite() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(2);
    click(
        &ctx,
        &mut editor,
        0.,
        crate::camera_profiles::film_looks::GROUP,
    );
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    let tile = node(&tree, &title).bounds().unwrap();
    // The star sits in the tile's top right corner.
    let star = egui::pos2(tile.x1 as f32 - 12., tile.y0 as f32 + 12.);
    frame(
        &ctx,
        &mut editor,
        0.2,
        vec![egui::Event::PointerMoved(star)],
    );
    let [down, up] = crate::app::testing::press_and_release(star);
    frame(&ctx, &mut editor, 0.3, down);
    frame(&ctx, &mut editor, 0.3, up);
    let key = crate::camera_profiles::manage::key(
        &look.name,
        look.enhanced.as_ref().map(|l| l.uuid.as_str()),
    );
    assert_eq!(
        editor
            .core
            .profile_menu
            .favorites
            .iter()
            .collect::<Vec<_>>(),
        [&key]
    );
    assert!(
        editor.core.document.edit.history().steps().0.is_empty(),
        "a star is no edit"
    );
}

/// The camera matrix is offered where the Profile menu offers it: not for a
/// rendered photo, which has its Embedded profile only.
#[test]
fn a_rendered_photo_has_no_camera_matrix_tile() {
    let (ctx, mut editor) = editor();
    let tree = frame(&ctx, &mut editor, 0., vec![]);
    assert!(crate::app::testing::labelled(&tree, super::MATRIX).is_some());
    editor.core.document.metadata.as_mut().unwrap().source = crate::camera_data::Source::Rendered;
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    assert!(crate::app::testing::labelled(&tree, super::MATRIX).is_none());
}

/// A search keeps the looks whose title or group it finds, every group open.
#[test]
fn a_search_shows_only_the_matching_looks() {
    let (ctx, mut editor) = editor();
    editor.core.looks.filter = "velvia".into();
    let tree = frame(&ctx, &mut editor, 0., vec![]);
    assert!(crate::app::testing::labelled(&tree, "Velvia-ish").is_some());
    assert!(crate::app::testing::labelled(&tree, "Provia-ish").is_none());
    editor.core.looks.filter = "no such look".into();
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    assert!(crate::app::testing::labelled(&tree, "Clear Search").is_some());
}

/// Folding the tab, or another tab, ends a look's preview.
#[test]
fn leaving_the_tab_ends_a_look_preview() {
    let (ctx, mut editor) = editor();
    editor.core.looks.hover = Some(("look".into(), std::time::Instant::now()));
    editor.core.presets.preview = Some(editor.core.document.edit.recipe().clone());
    ctx.run_ui(Default::default(), |ui| editor.develop_tab_panel(ui, false))
        .textures_delta
        .clear();
    assert!(editor.core.presets.preview.is_none());
    assert!(editor.core.looks.hover.is_none());
}

/// The tab is saved by name, and a name this version doesn't know reads as
/// Presets.
#[test]
fn the_looks_tab_is_saved_by_name() {
    use crate::app::shell::panels::DevelopTab;
    assert_eq!(
        serde_json::to_value(DevelopTab::Looks).unwrap(),
        serde_json::json!("looks")
    );
    assert_eq!(DevelopTab::from("looks".to_string()), DevelopTab::Looks);
    assert_eq!(DevelopTab::from("later".to_string()), DevelopTab::Presets);
}

/// Two DCPs of one name for one camera are two tiles: the listing tells them
/// apart by their titles. The camera matrix has a tile key of its own.
#[test]
fn profiles_of_one_name_have_tiles_of_their_own() {
    let m = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    };
    let p = Arc::new(CameraProfile::embedded(&m));
    let a = super::tile_key(Some(&p), "Camera Standard (a.dcp)");
    let b = super::tile_key(Some(&p), "Camera Standard (b.dcp)");
    assert_ne!(a, b);
    assert_ne!(super::tile_key(None, super::MATRIX), a);
}

/// Basic's Browse looks button opens the Looks tab on the photo's look, its group
/// opened again though it had been closed.
#[test]
fn browse_looks_opens_the_tab_on_the_current_group() {
    use crate::app::shell::panels::DevelopTab;
    use crate::app::testing::{centre, controls_frame, labelled, press_and_release};
    let (ctx, mut editor) = editor();
    editor.core.panels.develop_tab = DevelopTab::Presets;
    let (title, look) = fuji(&editor).remove(3);
    editor.core.document.edit.setup_mut().profile = Some(look);
    ctx.data_mut(|d| {
        d.insert_temp(
            super::group_open_id(&super::SectionId::Group(
                crate::camera_profiles::film_looks::GROUP.into(),
            )),
            false,
        )
    });
    controls_frame(&ctx, &mut editor, vec![]);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "Browse looks")));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    assert_eq!(editor.core.panels.develop_tab, DevelopTab::Looks);
    #[cfg(not(target_os = "windows"))]
    assert!(editor.develop_tabs_shown());
    let tree = frame(&ctx, &mut editor, 1., vec![]);
    assert!(
        labelled(&tree, &title).is_some(),
        "the look's group is open"
    );
    // A second click folds the tab away again, as its rail button does.
    #[cfg(not(target_os = "windows"))]
    {
        let tree = controls_frame(&ctx, &mut editor, vec![]);
        let [down, up] = press_and_release(centre(&node(&tree, "Browse looks")));
        controls_frame(&ctx, &mut editor, down);
        controls_frame(&ctx, &mut editor, up);
        assert!(!editor.develop_tabs_shown());
    }
}

/// With another tab showing, Browse looks switches to Looks rather than
/// folding the panel.
#[cfg(not(target_os = "windows"))]
#[test]
fn browse_looks_switches_from_another_open_tab() {
    use crate::app::shell::panels::DevelopTab;
    use crate::app::testing::{centre, controls_frame, press_and_release};
    let (ctx, mut editor) = editor();
    editor.core.panels.develop_tab = DevelopTab::Presets;
    assert!(editor.open_develop_tabs());
    controls_frame(&ctx, &mut editor, vec![]);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "Browse looks")));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    assert_eq!(editor.core.panels.develop_tab, DevelopTab::Looks);
    assert!(editor.develop_tabs_shown());
}

/// Resting on a profile in Basic's Profile menu previews it on the photo, as a
/// Looks tile does; moving off the menu shows the edit again, unchanged.
#[test]
fn hovering_a_profile_in_the_menu_previews_it() {
    use crate::app::testing::{centre, controls_frame, labelled, press_and_release};
    let (ctx, mut editor) = editor();
    let layout = crate::app::develop::panels::inspector::profile_menu::layout(
        &editor.core.document.profiles,
        &editor.core.document.profile_groups,
        &editor.core.profile_menu,
    );
    let current = editor.core.document.edit.recipe().profile.clone();
    let (title, other) = layout
        .top
        .iter()
        .find(|(_, p)| !super::same(Some(p), current.as_ref()))
        .map(|(t, p)| (t.clone(), (*p).clone()))
        .expect("a second top-level profile");
    controls_frame(&ctx, &mut editor, vec![]);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "Profile")));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    // The menu's items are in the tree from the frame after the click.
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let at = centre(labelled(&tree, &title).expect("the menu is open"));
    controls_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(
        editor.settings_on_screen().profile,
        current,
        "no preview before the pointer has rested"
    );
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    controls_frame(&ctx, &mut editor, vec![]);
    assert_eq!(editor.settings_on_screen().profile.as_ref(), Some(&other));
    assert_eq!(editor.core.document.edit.recipe().profile, current);
    assert!(editor.core.document.edit.history().steps().0.is_empty());
    // Off the menu, onto the empty foot of the panel.
    let away = egui::pos2(160., 1590.);
    controls_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(away)]);
    assert_eq!(editor.settings_on_screen().profile, current);
}

/// Clicking a profile that the Profile menu is already previewing ends the
/// preview and schedules a single render for the chosen edit, rather than
/// scheduling once on preview teardown and a second time when the edit frame
/// finishes.
#[test]
fn clicking_a_previewed_menu_profile_renders_once() {
    use crate::app::testing::{centre, controls_frame, labelled, press_and_release};
    let (ctx, mut editor) = editor();
    let layout = crate::app::develop::panels::inspector::profile_menu::layout(
        &editor.core.document.profiles,
        &editor.core.document.profile_groups,
        &editor.core.profile_menu,
    );
    let current = editor.core.document.edit.recipe().profile.clone();
    let (title, other) = layout
        .top
        .iter()
        .find(|(_, p)| !super::same(Some(p), current.as_ref()))
        .map(|(t, p)| (t.clone(), (*p).clone()))
        .expect("a second top-level profile");
    controls_frame(&ctx, &mut editor, vec![]);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "Profile")));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let at = centre(labelled(&tree, &title).expect("the menu is open"));
    controls_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(at)]);
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    controls_frame(&ctx, &mut editor, vec![]);
    assert!(editor.core.presets.preview.is_some());
    assert_eq!(editor.settings_on_screen().profile.as_ref(), Some(&other));

    let before = editor.preview.task.id();
    let [down, up] = press_and_release(at);
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    assert_eq!(
        editor.core.document.edit.recipe().profile.as_ref(),
        Some(&other)
    );
    assert!(editor.core.presets.preview.is_none());
    assert!(editor.core.looks.menu_hover.is_none());
    assert_eq!(
        editor.preview.task.id(),
        before + 1,
        "choosing a previewed profile schedules one render, not two"
    );
}

/// The Presets and Looks tabs end their own hovers in every frame the pointer
/// is off them; that leaves the Profile menu's preview alone.
#[test]
fn the_tabs_leave_the_profile_menus_preview_alone() {
    let (ctx, mut editor) = editor();
    let (_, look) = fuji(&editor).remove(0);
    let m = editor.core.document.metadata.clone().unwrap();
    let preview = super::chosen(editor.core.document.edit.recipe(), Some(&look), &m);
    editor.core.looks.menu_hover = Some((Some(look), std::time::Instant::now()));
    editor.core.presets.preview = Some(preview.clone());
    for tab in [
        crate::app::shell::panels::DevelopTab::Presets,
        crate::app::shell::panels::DevelopTab::Looks,
    ] {
        editor.core.panels.develop_tab = tab;
        frame(&ctx, &mut editor, 0., vec![]);
        ctx.run_ui(Default::default(), |ui| editor.develop_tab_panel(ui, true))
            .textures_delta
            .clear();
        assert_eq!(
            editor.core.presets.preview.as_ref(),
            Some(&preview),
            "{tab:?}"
        );
    }
    editor.end_menu_profile_hover();
    assert!(editor.core.presets.preview.is_none());
}

/// A frame of the window without Basic's panel (a tool's drawer in its place,
/// or the Library) ends the Profile menu's preview, which went with the menu.
#[test]
fn the_menus_preview_ends_when_its_panel_is_not_drawn() {
    use crate::app::develop::state::Tool;
    for away in ["drawer", "library"] {
        let (ctx, mut editor) = editor();
        editor.core.module = Module::Develop;
        editor.onboarding.visible = false;
        let window = |e: &mut Editor| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 900.),
                    )),
                    ..Default::default()
                },
                |ui| e.draw(ui),
            )
            .textures_delta
            .clear();
        };
        window(&mut editor);
        let (_, look) = fuji(&editor).remove(0);
        let m = editor.core.document.metadata.clone().unwrap();
        editor.core.presets.preview = Some(super::chosen(
            editor.core.document.edit.recipe(),
            Some(&look),
            &m,
        ));
        editor.core.looks.menu_hover = Some((Some(look), std::time::Instant::now()));
        match away {
            "drawer" => editor.view.set_tool(Tool::Crop),
            _ => editor.core.module = Module::Library,
        }
        window(&mut editor);
        assert!(editor.core.presets.preview.is_none(), "{away}");
        assert!(editor.core.looks.menu_hover.is_none(), "{away}");
    }
}

/// Amount shows only for a profile that has one, rather than dimmed at 100%.
/// Other panels have sliders called Amount too, so Basic's is told apart by
/// sitting just under the Profile menu.
#[test]
fn amount_shows_only_for_a_profile_that_has_one() {
    use crate::app::testing::controls_frame;
    let (ctx, mut editor) = editor();
    let none = editor
        .core
        .document
        .profiles
        .iter()
        .find(|p| !p.supports_amount())
        .cloned()
        .expect("a profile without an Amount");
    let (_, look) = fuji(&editor).remove(0);
    assert!(look.supports_amount());
    let profile_amount = |tree: &egui::accesskit::TreeUpdate| {
        let menu = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == egui::accesskit::Role::ComboBox && n.label() == Some("Profile"))
            .and_then(|n| n.bounds())
            .expect("the Profile menu");
        tree.nodes.iter().map(|(_, n)| n).any(|n| {
            n.label() == Some("Amount")
                && n.bounds()
                    .is_some_and(|b| b.y0 >= menu.y1 && b.y0 < menu.y1 + 60.)
        })
    };
    editor.core.document.edit.setup_mut().profile = Some(none);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    assert!(!profile_amount(&tree));
    editor.core.document.edit.setup_mut().profile = Some(look);
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    assert!(profile_amount(&tree));
}

/// The Looks tab of the test scene with the built-in profiles, in a `width`-point
/// column: the photo decoded unless `photo` is false.
fn with_scene(e: &mut Editor, photo: bool) {
    let image = crate::app::presets::thumbnails_editor_tests::scene();
    e.core.module = Module::Develop;
    e.core.document.metadata = Some(image.metadata.clone());
    let listed = crate::camera_profiles::listed_from(&[], &image.metadata);
    e.core.document.profiles = listed.profiles;
    e.core.document.profile_groups = listed.groups;
    if photo {
        e.core.document.set_image(image);
        e.core.document.path = Some("scene.dng".into());
    }
    e.core.panels.develop_tab = crate::app::shell::panels::DevelopTab::Looks;
}

/// Renders the tiles of every open section as the worker does, except those
/// titled in `failed` (which fail) and `missing` (left to come), and stops the
/// worker.
fn rendered(e: &mut Editor, ctx: &egui::Context, width: f32, failed: &[&str], missing: &[&str]) {
    use crate::app::presets::thumbnails::{JobView, Render, Renderer, TileChange};
    // The shot panel's 8 pt margins, then the grid's own inset on each side.
    let inset = crate::app::ui::design::inset::ADJUSTMENT_CONTENT;
    let side = ((width - 2. * (8. + inset) - 4.) / 2.).floor();
    let edge = (side * 2.) as u32;
    let Some(image) = e.core.document.full().cloned() else {
        return;
    };
    let none = crate::lens::lensfun::installed::Handle::none();
    let m = e.core.document.metadata.clone().unwrap();
    let rendered = m.is_rendered();
    let current = e.core.document.edit.recipe().profile.clone();
    let sections = super::sections(
        &e.core.document.profiles,
        &e.core.document.profile_groups,
        &e.core.profile_menu,
        !rendered,
        current.as_ref(),
        &e.core.looks.filter,
    );
    let mut renderer = Renderer::default();
    let job = JobView {
        image: &image,
        recipe: e.core.document.edit.recipe(),
        metadata: &m,
        profiles: &e.core.document.profiles,
        lensfun: &none,
        monitor: None,
        filter_host: None,
        edge,
    };
    let open = |s: &super::Section| {
        !e.core.looks.filter.trim().is_empty()
            || ctx
                .data(|d| d.get_temp::<bool>(super::group_open_id(&s.id)))
                .unwrap_or(s.open)
    };
    let tiles = (sections.iter())
        .filter(|s| open(s))
        .flat_map(|s| &s.tiles)
        .filter(|t| !missing.contains(&t.title.as_str()))
        .map(|t| {
            let result = if failed.contains(&t.title.as_str()) {
                Err("The look's table could not be read".to_string())
            } else {
                renderer
                    .tile(
                        &job,
                        TileChange::Profile(t.profile.as_ref()),
                        &std::sync::atomic::AtomicBool::new(false),
                    )
                    .map_err(|e| e.to_string())
            };
            (t.key.clone(), result)
        })
        .collect();
    let inputs = super::look_inputs(&e.core.document, &none, e.view.display_profile(), None);
    e.core
        .look_thumbnails
        .show_for_test(&inputs.unwrap(), edge, tiles);
    e.look_thumbnail_textures.prune(&e.core.look_thumbnails);
}

fn tab(e: &mut Editor, ctx: &egui::Context, width: f32, height: f32) {
    crate::app::ui::shots::panel(ctx, width, |ui| {
        ui.allocate_ui(egui::vec2(width, height), |ui| {
            e.ensure_aspect_read();
            e.looks_ui(ui);
            e.reconcile_view();
        });
    });
}

fn look_named(e: &Editor, name: &str) -> Arc<CameraProfile> {
    e.core
        .document
        .profiles
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("{name}"))
        .clone()
}

#[test]
fn shots_of_the_looks_tab() {
    use crate::app::ui::shots::shot;
    let size = egui::vec2(261., 900.);
    let typical = |e: &mut Editor| {
        with_scene(e, true);
        e.core.document.edit.setup_mut().profile = Some(look_named(e, "Classic Chrome-ish"));
        let velvia = look_named(e, "Velvia-ish");
        e.core
            .profile_menu
            .favorites
            .insert(super::favorite_key(&velvia));
    };
    shot(
        "looks-grid-typical",
        size,
        |e, ctx| {
            typical(e);
            rendered(e, ctx, 245., &[], &[]);
        },
        |e, ctx| tab(e, ctx, 245., 880.),
    );
    shot(
        "looks-grid-failed-and-waiting",
        size,
        |e, ctx| {
            typical(e);
            rendered(e, ctx, 245., &["Astia-ish"], &["Acros-ish", "Acros +G-ish"]);
        },
        |e, ctx| tab(e, ctx, 245., 880.),
    );
    shot(
        "looks-grid-search",
        egui::vec2(261., 520.),
        |e, ctx| {
            typical(e);
            e.core.looks.filter = "acros".into();
            rendered(e, ctx, 245., &[], &[]);
        },
        |e, ctx| tab(e, ctx, 245., 500.),
    );
    shot(
        "looks-grid-search-no-match",
        egui::vec2(261., 360.),
        |e, _| {
            typical(e);
            e.core.looks.filter = "kodachrome".into();
        },
        |e, ctx| tab(e, ctx, 245., 340.),
    );
    shot(
        "looks-list",
        size,
        |e, _| {
            typical(e);
            e.core.looks.view = crate::app::presets::PresetView::List;
        },
        |e, ctx| tab(e, ctx, 245., 880.),
    );
    shot(
        "looks-no-photo",
        egui::vec2(261., 520.),
        |e, _| with_scene(e, false),
        |e, ctx| tab(e, ctx, 245., 500.),
    );
    let narrow = crate::app::shell::workspace::PRESETS_MIN;
    shot(
        "looks-grid-narrow",
        egui::vec2(narrow + 16., 640.),
        move |e, ctx| {
            typical(e);
            rendered(e, ctx, narrow, &[], &[]);
        },
        move |e, ctx| tab(e, ctx, narrow, 620.),
    );
    let basic = |e: &mut Editor, ctx: &egui::Context| {
        crate::app::ui::shots::panel(ctx, 324., |ui| {
            e.ensure_aspect_read();
            e.controls(ui);
            e.reconcile_view();
        });
    };
    shot(
        "basic-profile-with-browse-looks",
        egui::vec2(340., 260.),
        |e, _| typical(e),
        basic,
    );
    // A profile without an Amount: the slider is gone, not dimmed.
    shot(
        "basic-profile-without-amount",
        egui::vec2(340., 260.),
        |e, _| {
            typical(e);
            let plain = e
                .core
                .document
                .profiles
                .iter()
                .find(|p| !p.supports_amount())
                .cloned();
            e.core.document.edit.setup_mut().profile = plain;
        },
        basic,
    );
}

/// A black & white look clicked on a color photo converts it, in the same
/// History step that chooses it, as the Profile menu does. (The Fuji-ish
/// monochromes are color looks with no saturation: they don't convert.)
#[test]
fn clicking_a_black_and_white_look_converts_the_photo_in_one_step() {
    use crate::model::recipe::Treatment;
    let (ctx, mut editor) = editor();
    let mut mono = (*fuji(&editor).remove(0).1).clone();
    mono.name = "Test Monochrome".into();
    mono.enhanced.as_mut().unwrap().monochrome = true;
    editor.core.document.profiles.push(Arc::new(mono));
    assert_eq!(
        editor.core.document.edit.recipe().treatment(),
        Treatment::Color
    );
    // Searched for, so its tile is on screen; unlike the title, so the search
    // field isn't found for it.
    editor.core.looks.filter = "monochrom".into();
    click(&ctx, &mut editor, 0.1, "Test Monochrome");
    assert_eq!(
        editor
            .core
            .document
            .edit
            .recipe()
            .profile
            .as_ref()
            .map(|p| p.name.as_str()),
        Some("Test Monochrome")
    );
    // The photo's own Black & White setting is on, not only the profile's.
    assert!(editor.core.document.edit.recipe().effects.monochrome);
    assert_eq!(
        editor.core.document.edit.recipe().treatment(),
        Treatment::BlackWhite
    );
    assert_eq!(editor.core.document.edit.history().steps().1, 1);
}

/// Clicking the look the photo already has changes nothing, as choosing it again
/// in the Profile menu does: its Amount stays.
#[test]
fn clicking_the_photos_own_look_keeps_its_amount() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(4);
    let r = editor.core.document.edit.setup_mut();
    r.profile = Some(look);
    r.profile_amount = 0.4;
    // Searched for, so its tile is on screen; unlike the title, so the search
    // field isn't found for it.
    editor.core.looks.filter = title.to_lowercase().replace("-ish", "");
    click(&ctx, &mut editor, 0.1, &title);
    assert_eq!(editor.core.document.edit.recipe().profile_amount, 0.4);
    assert!(editor.core.document.edit.history().steps().0.is_empty());
}

/// A tile or a hover of the photo's own look shows the edit as it is, its Amount
/// included, as a click on it changes nothing.
#[test]
fn the_photos_own_look_previews_as_it_is() {
    let (_ctx, mut editor) = editor();
    let (_, look) = fuji(&editor).remove(4);
    let r = editor.core.document.edit.setup_mut();
    r.profile = Some(look.clone());
    r.profile_amount = 0.4;
    let m = editor.core.document.metadata.clone().unwrap();
    let recipe = editor.core.document.edit.recipe();
    assert_eq!(super::chosen(recipe, Some(&look), &m).profile_amount, 0.4);
    assert_eq!(super::chosen(recipe, None, &m).profile_amount, 1.);
}

/// Browse looks shows a favorite in its group, Favorites left as it was, and in
/// Favorites once its group is hidden.
#[test]
fn browse_looks_finds_a_favorite_in_its_group_or_in_favorites() {
    use crate::camera_profiles::film_looks::GROUP;
    let (_ctx, mut editor) = editor();
    let (_, look) = fuji(&editor).remove(3);
    let key = super::favorite_key(&look);
    editor.core.document.edit.setup_mut().profile = Some(look);
    editor.core.profile_menu.favorites.insert(key);
    let section = |e: &Editor| e.core.looks.reveal.as_ref().map(|(s, _)| s.clone());
    editor.browse_looks();
    assert_eq!(
        section(&editor),
        Some(super::SectionId::Group(GROUP.into()))
    );
    editor.core.profile_menu.hidden_groups.insert(GROUP.into());
    editor.browse_looks();
    assert_eq!(section(&editor), Some(super::SectionId::Favorites));
}

/// Hovering the photo's own active look (including leaving the pointer on a
/// tile after clicking it) never activates a redundant preview.
#[test]
fn hovering_the_photos_own_look_sets_no_preview() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(1);
    let other_title = fuji(&editor).remove(0).0;
    click(
        &ctx,
        &mut editor,
        0.,
        crate::camera_profiles::film_looks::GROUP,
    );
    // Hover another look first so a preview is active.
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    let other_at = crate::app::testing::centre(&node(&tree, &other_title));
    frame(
        &ctx,
        &mut editor,
        0.2,
        vec![egui::Event::PointerMoved(other_at)],
    );
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    frame(&ctx, &mut editor, 0.6, vec![]);
    assert!(editor.core.presets.preview.is_some());

    // Click the target look and leave the pointer resting on it past HOVER_PREVIEW.
    click(&ctx, &mut editor, 0.7, &title);
    assert_eq!(
        editor.core.document.edit.recipe().profile.as_ref(),
        Some(&look)
    );
    assert!(editor.core.presets.preview.is_none());
    let tree = frame(&ctx, &mut editor, 0.8, vec![]);
    let at = crate::app::testing::centre(&node(&tree, &title));
    frame(&ctx, &mut editor, 0.9, vec![egui::Event::PointerMoved(at)]);
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    frame(&ctx, &mut editor, 1.3, vec![]);
    assert!(
        editor.core.presets.preview.is_none(),
        "active look should not set a hover preview"
    );
    assert!(editor.core.looks.hover.is_none());
}

/// A user profile group named "Favorites" keeps its own open state, widget ids
/// and Browse looks reveal target apart from the built-in Favorites section.
#[test]
fn a_group_named_favorites_stays_separate_from_the_favorites_section() {
    let (ctx, mut editor) = editor();
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("library");
    let dir = temp.path().join("Favorites");
    std::fs::create_dir_all(&dir).unwrap();
    let cube = dir.join("Warm.cube");
    let mut text = String::from("LUT_3D_SIZE 2\n");
    for b in [0., 1.] {
        for g in [0., 1.] {
            for r in [0f32, 1.] {
                text += &format!("{} {g} {b}\n", (r + 0.1).min(1.));
            }
        }
    }
    std::fs::write(&cube, text).unwrap();
    let m = editor.core.document.metadata.clone().unwrap();
    crate::camera_profiles::import_into_dir(&[cube], &library, Default::default()).unwrap();
    let listed = crate::camera_profiles::listed_from(&[library], &m);
    let warm = listed
        .profiles
        .iter()
        .find(|p| p.name == "Warm")
        .expect("imported Warm look")
        .clone();
    editor.core.document.profiles = listed.profiles;
    editor.core.document.profile_groups = listed.groups;
    editor
        .core
        .profile_menu
        .favorites
        .insert(super::favorite_key(&warm));
    editor.core.document.edit.setup_mut().profile = Some(warm);

    assert_ne!(
        super::group_open_id(&super::SectionId::Favorites),
        super::group_open_id(&super::SectionId::Group("Favorites".into()))
    );

    // Browse looks targets the user's "Favorites" group, not the built-in
    // Favorites section, until that group is hidden.
    editor.browse_looks();
    assert_eq!(
        editor.core.looks.reveal.as_ref().map(|(id, _)| id.clone()),
        Some(super::SectionId::Group("Favorites".into()))
    );
    editor
        .core
        .profile_menu
        .hidden_groups
        .insert("Favorites".into());
    editor.browse_looks();
    assert_eq!(
        editor.core.looks.reveal.as_ref().map(|(id, _)| id.clone()),
        Some(super::SectionId::Favorites)
    );
    editor.core.profile_menu.hidden_groups.clear();

    // Closing the built-in Favorites section leaves the user's "Favorites"
    // group open, and both render cleanly with distinct widget ids.
    ctx.data_mut(|d| {
        d.insert_temp(super::group_open_id(&super::SectionId::Favorites), false);
        d.insert_temp(
            super::group_open_id(&super::SectionId::Group("Favorites".into())),
            true,
        );
    });
    let tree = frame(&ctx, &mut editor, 0., vec![]);
    assert!(
        crate::app::testing::labelled(&tree, "Warm").is_some(),
        "user Favorites group stays open when built-in Favorites is closed"
    );
    ctx.data_mut(|d| {
        d.insert_temp(super::group_open_id(&super::SectionId::Favorites), true);
    });
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    let warm_nodes = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some("Warm"))
        .count();
    assert_eq!(warm_nodes, 2, "both sections draw distinct Warm tiles");
}

/// With no photo open, the Looks tab does not list Default (camera matrix).
#[test]
fn no_photo_open_lists_no_camera_matrix_tile() {
    let (ctx, mut editor) = editor();
    editor.core.document.close();
    editor.core.looks.clear_document();
    let tree = frame(&ctx, &mut editor, 0., vec![]);
    assert!(crate::app::testing::labelled(&tree, super::MATRIX).is_none());
}

/// Editing the photo (e.g. via a shortcut or Undo) while hovering a look drops
/// the stale hover preview so the edit shows at once.
#[test]
fn editing_while_hovering_a_look_ends_the_preview() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(0);
    click(
        &ctx,
        &mut editor,
        0.,
        crate::camera_profiles::film_looks::GROUP,
    );
    let tree = frame(&ctx, &mut editor, 0.1, vec![]);
    let at = crate::app::testing::centre(&node(&tree, &title));
    frame(&ctx, &mut editor, 0.2, vec![egui::Event::PointerMoved(at)]);
    std::thread::sleep(crate::app::presets::HOVER_PREVIEW);
    frame(&ctx, &mut editor, 0.6, vec![]);
    assert_eq!(editor.settings_on_screen().profile.as_ref(), Some(&look));

    // Edit via change_edit (same path as shortcuts / commands) without moving pointer.
    editor.change_edit(None, |r| r.exposure = 1.0);
    assert!(editor.core.presets.preview.is_none());
    assert!(editor.core.looks.hover.is_none());
    assert_eq!(editor.settings_on_screen().exposure, 1.0);
}

/// The Looks tab caches its built sections and active tile key across frames
/// (including for a deserialized `Arc<CameraProfile>` distinct from
/// `document.profiles`) and invalidates when inputs change.
#[test]
fn section_cache_reuses_sections_and_invalidates_on_changes() {
    let (ctx, mut editor) = editor();
    let (title, look) = fuji(&editor).remove(2);
    // Simulate a saved edit whose profile is a separate Arc with identical content.
    let deserialized = Arc::new((*look).clone());
    assert!(!Arc::ptr_eq(&look, &deserialized));
    editor.core.document.edit.setup_mut().profile = Some(deserialized);

    frame(&ctx, &mut editor, 0., vec![]);
    let first_ptr = Arc::as_ptr(&editor.core.looks.cache.as_ref().unwrap().sections);
    assert_eq!(
        editor
            .core
            .looks
            .cache
            .as_ref()
            .unwrap()
            .selected_key
            .as_deref(),
        Some(super::tile_key(Some(&look), &title).as_str())
    );

    // Next frame with unchanged inputs reuses the exact same Arc<Vec<Section>>.
    frame(&ctx, &mut editor, 0.1, vec![]);
    let second_ptr = Arc::as_ptr(&editor.core.looks.cache.as_ref().unwrap().sections);
    assert_eq!(first_ptr, second_ptr);

    // Changing the filter invalidates the cache.
    editor.core.looks.filter = "velvia".into();
    frame(&ctx, &mut editor, 0.2, vec![]);
    let third_ptr = Arc::as_ptr(&editor.core.looks.cache.as_ref().unwrap().sections);
    assert_ne!(first_ptr, third_ptr);
}

/// An original synthetic DCP named `name` for `camera`, with a straight-line tone
/// curve as RawTherapee's and ART's have, and a public-domain notice.
fn flat_dcp(camera: &str, name: &str, gain: i32) -> Vec<u8> {
    let text = |s: &str| format!("{s}\0").into_bytes();
    let curve: Vec<u8> = [0f32, 0., 1., 1.]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let matrix: Vec<u8> = (0..9)
        .flat_map(|i| [if i % 4 == 0 { gain } else { 0 }, 1])
        .flat_map(i32::to_le_bytes)
        .collect();
    let entries: [(u16, u16, u32, Vec<u8>); 5] = [
        (50708, 2, camera.len() as u32 + 1, text(camera)),
        (50936, 2, name.len() as u32 + 1, text(name)),
        (50940, 11, 4, curve),
        (50942, 2, 14, text("public domain")),
        (50964, 10, 9, matrix),
    ];
    let mut at = 8 + 2 + entries.len() * 12 + 4;
    let mut bytes = b"IIRC".to_vec();
    bytes.extend(8u32.to_le_bytes());
    bytes.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, data) in &entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend((at as u32).to_le_bytes());
        at += data.len();
    }
    bytes.extend(0u32.to_le_bytes());
    for (.., data) in entries {
        bytes.extend(data);
    }
    bytes
}

/// The scene from "Test Camera", with two community profiles for it installed,
/// RawTherapee's and ART's, and the photo on RawTherapee's Color.
fn with_community_scene(e: &mut Editor) {
    let files = [
        (
            "rawtherapee",
            "TEST CAMERA.dcp",
            flat_dcp("Test Camera", "TEST CAMERA", 1),
        ),
        // A file name of its own: the two names differ only in case.
        (
            "art",
            "Test Camera ART.dcp",
            flat_dcp("Test Camera", "Test Camera", 2),
        ),
    ];
    with_community_files(e, ("Test", "Camera"), &files, "TEST CAMERA Color");
}

/// The scene as a photo from the camera `make` `model`, with `files` installed as
/// the community profiles (source, file name, bytes) of a catalogue of their own,
/// and the photo on the look named `on`.
fn with_community_files(
    e: &mut Editor,
    (make, model): (&str, &str),
    files: &[(&str, &str, Vec<u8>)],
    on: &str,
) {
    use crate::camera_profiles::catalogue::Catalogue;
    with_scene(e, true);
    let mut image = (*e.core.document.full().cloned().unwrap()).clone();
    image.metadata.make = make.into();
    image.metadata.model = model.into();
    let m = image.metadata.clone();
    e.core.document.set_image(Arc::new(image));
    let catalogue = Catalogue::for_test(
        &files
            .iter()
            .map(|(source, file, bytes)| (*source, *file, bytes.as_slice()))
            .collect::<Vec<_>>(),
    );
    // Kept for the run: the listing reads the files once, here.
    let dir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    for (_, file, bytes) in files {
        std::fs::write(dir.path().join(file), bytes).unwrap();
    }
    let listed =
        crate::camera_profiles::listed_from_with(&[dir.path().to_path_buf()], &m, catalogue);
    e.core.document.metadata = Some(m);
    e.core.document.profiles = listed.profiles;
    e.core.document.profile_groups = listed.groups;
    e.core.document.edit.setup_mut().profile = Some(look_named(e, on));
}

/// A Nikon Z f photo with RawTherapee's profile for it installed, as the catalogue
/// names it, on its Standard: the menu as someone with that camera meets it.
fn with_nikon_z_f_scene(e: &mut Editor) {
    let files = [(
        "rawtherapee",
        "NIKON Z F.dcp",
        flat_dcp("NIKON Z F", "NIKON Z F", 1),
    )];
    with_community_files(e, ("NIKON", "Z f"), &files, "NIKON Z F Standard");
}

/// A community profile's submenu, the closed menu on a community Standard and the
/// Looks tab's community sections, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_community_profiles() {
    use crate::app::ui::shots::shot;
    let basic = |e: &mut Editor, ctx: &egui::Context| {
        crate::app::ui::shots::panel(ctx, 324., |ui| {
            e.ensure_aspect_read();
            e.controls(ui);
            e.reconcile_view();
        });
    };
    shot(
        "basic-profile-community-standard",
        egui::vec2(340., 260.),
        |e, _| with_nikon_z_f_scene(e),
        basic,
    );
    crate::app::ui::shots::shot_after(
        "profile-menu-community",
        egui::vec2(760., 620.),
        |e, _| with_nikon_z_f_scene(e),
        basic,
        |harness| {
            use egui_kittest::kittest::Queryable;
            harness.get_by_label("Profile").click();
            harness.run_steps(4);
            // Onto the profile's group, which opens its submenu.
            harness.get_by_label("NIKON Z F (RawTherapee) ⏵").hover();
            harness.run_steps(4);
        },
    );
    shot(
        "looks-grid-community",
        egui::vec2(261., 1100.),
        |e, ctx| {
            with_nikon_z_f_scene(e);
            rendered(e, ctx, 245., &[], &[]);
        },
        |e, ctx| tab(e, ctx, 245., 1080.),
    );
}

/// A community Color starred as a favourite has one tile key, in Favorites and
/// in its own section alike: chosen, its tile shows chosen in both places.
#[test]
fn a_favourite_community_look_is_one_tile_in_both_its_places() {
    let (_, mut e) = editor();
    with_community_scene(&mut e);
    let color = look_named(&e, "TEST CAMERA Color");
    e.core
        .profile_menu
        .favorites
        .insert(super::favorite_key(&color));
    let cache = super::SectionCache::build(
        &e.core.document.profiles,
        &e.core.document.profile_groups,
        &e.core.profile_menu,
        true,
        Some(&color),
        "",
    );
    let keys: Vec<_> = cache
        .sections
        .iter()
        .flat_map(|s| &s.tiles)
        .filter(|t| t.profile.as_ref().is_some_and(|p| Arc::ptr_eq(p, &color)))
        .map(|t| t.key.clone())
        .collect();
    assert_eq!(keys.len(), 2, "in Favorites and its section");
    assert!(keys.iter().all(|k| Some(k) == cache.selected_key.as_ref()));
}

/// Searching the Looks tab for a community profile's source finds all three of
/// its versions, though their tiles are titled Color, Standard and Flat.
#[test]
fn searching_for_a_community_source_finds_its_versions() {
    let (_, mut e) = editor();
    with_community_scene(&mut e);
    let found = super::sections(
        &e.core.document.profiles,
        &e.core.document.profile_groups,
        &e.core.profile_menu,
        true,
        None,
        "rawtherapee",
    );
    let names: Vec<_> = found.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["TEST CAMERA (RawTherapee)"], "{names:?}");
    assert!(found.iter().all(|s| s.tiles.len() == 3));
}

/// Searching for a community profile by its full title, as Favorites and the closed
/// menu show it, finds that version though its tile has the short title.
#[test]
fn searching_for_a_community_profiles_full_title_finds_it() {
    let (_, mut e) = editor();
    with_community_scene(&mut e);
    // Two sources have a profile for this camera, so its name alone finds both.
    for (query, count) in [
        ("test camera standard", 2),
        ("TEST CAMERA Standard (RawTherapee)", 1),
    ] {
        let found = super::sections(
            &e.core.document.profiles,
            &e.core.document.profile_groups,
            &e.core.profile_menu,
            true,
            None,
            query,
        );
        let titles: Vec<_> = found
            .iter()
            .flat_map(|s| s.tiles.iter().map(|t| t.title.as_str()))
            .collect();
        assert_eq!(titles, vec!["Standard"; count], "{query}");
    }
}
