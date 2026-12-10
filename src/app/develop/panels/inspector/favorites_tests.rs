use super::{catalog, home, label};
use crate::app::Editor;
use crate::app::develop::favorites::Favorite;
use crate::app::preferences::session::Session;
use crate::app::ui::shots;
use crate::camera_data::Metadata;
use crate::model::panels::{Panel, PanelState};
use crate::model::params::ParameterId;
use eframe::egui;
use egui_kittest::kittest::{NodeT, Queryable};
use std::collections::HashSet;

/// Every pinnable control has one home, a name of its own and a key that reads
/// back as it.
#[test]
fn every_pinnable_control_has_one_home_and_a_name_of_its_own() {
    let mut names = HashSet::new();
    let mut count = 0;
    for section in catalog() {
        for favorite in section.favorites {
            count += 1;
            assert_eq!(home(favorite).map(|s| s.title), Some(section.title));
            assert!(names.insert(label(favorite)), "{} twice", label(favorite));
            assert_eq!(Favorite::from_key(&favorite.key()), Some(favorite));
        }
    }
    assert_eq!(names.len(), count);
    assert_eq!(label(Favorite::Setting(ParameterId::Temperature)), "Temp");
    assert_eq!(
        label(Favorite::Setting(ParameterId::VignetteAmount)),
        "Vignette Amount"
    );
    assert_eq!(
        home(Favorite::Setting(ParameterId::Midtone)).map(|s| s.title),
        None
    );
}

fn attach_test_image(e: &mut Editor, metadata: Metadata) {
    e.core.document.metadata = Some(metadata.clone());
    e.core
        .document
        .set_image(std::sync::Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: metadata.width,
            height: metadata.height,
            pixels: vec![[0.1; 3]; (metadata.width * metadata.height) as usize].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
}

fn photo() -> Metadata {
    Metadata {
        width: 300,
        height: 200,
        ..Default::default()
    }
}

/// Develop's right panel and its rail, for an editor `setup` prepares.
fn harness(
    setup: impl FnOnce(&mut Editor) + 'static,
) -> egui_kittest::Harness<'static, Option<Editor>> {
    let mut setup = Some(setup);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(340., 900.))
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Session::default(), None);
                    attach_test_image(&mut e, photo());
                    e.view.histogram_shown = false;
                    if let Some(setup) = setup.take() {
                        setup(&mut e);
                    }
                    e
                });
                editor.develop_rail_edge(ui);
                editor.develop_right_panel(ui);
            },
            None::<Editor>,
        );
    harness.run_steps(2);
    harness
}

fn editor<'a>(harness: &'a egui_kittest::Harness<'_, Option<Editor>>) -> &'a Editor {
    harness.state().as_ref().unwrap()
}

fn right_click(harness: &mut egui_kittest::Harness<'_, Option<Editor>>, at: egui::Pos2) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerMoved(at));
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(1);
}

/// Moves the slider named `name` up a step with the Up key, over its row.
fn nudge(harness: &mut egui_kittest::Harness<'_, Option<Editor>>, name: &str) {
    let at = harness.get_by_label(name).rect().center();
    harness.hover_at(at);
    harness.key_press(egui::Key::ArrowUp);
    harness.run_steps(2);
}

fn last_step(e: &Editor) -> String {
    let (steps, applied) = e.core.document.edit.history().steps();
    steps[..applied]
        .last()
        .map(|s| s.name.clone())
        .unwrap_or_default()
}

/// A right-click on a slider in Edit pins it, and Favorites then shows it.
#[test]
fn a_right_click_in_edit_pins_the_slider() {
    let mut harness = harness(|_| {});
    let exposure = harness.get_by_label("Exposure").rect();
    right_click(
        &mut harness,
        egui::pos2(exposure.left() + 4., exposure.center().y),
    );
    harness.get_by_label("Add Exposure to Favorites").click();
    harness.run_steps(2);
    let pinned = editor(&harness).view.favorites.pinned();
    assert_eq!(pinned, [Favorite::Setting(ParameterId::Exposure)]);
}

/// A pinned slider of a switched-off panel says so, turns the panel on when
/// moved, and names its History step itself, whatever context Edit, a mask or
/// the curves above it left.
#[test]
fn a_pinned_slider_names_its_step_and_turns_its_panel_on() {
    let mut harness = harness(|e| {
        for favorite in [
            Favorite::ToneCurve,
            Favorite::Setting(ParameterId::Exposure),
            Favorite::Setting(ParameterId::VignetteAmount),
        ] {
            e.view.favorites.toggle(favorite);
        }
        e.view.favorites.show(true);
        let r = e.core.document.edit.setup_mut();
        r.panels.set(Panel::Effects, PanelState::Off);
    });
    harness.get_by_label("Effects is off: a change turns it on.");
    harness.ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new("rawmakase-edit-context"),
            "Blue Primary".to_string(),
        )
    });
    nudge(&mut harness, "Vignette Amount");
    let e = editor(&harness);
    let r = e.core.document.edit.recipe();
    assert!(r.effects.vignette > 0.);
    assert_eq!(r.panels.state(Panel::Effects), PanelState::On);
    assert_eq!(last_step(e), "Vignette Amount");
    nudge(&mut harness, "Exposure");
    assert_eq!(last_step(editor(&harness)), "Exposure");
}

/// A pinned Defringe names its steps as in Lens Corrections, its hue range's
/// upper end too, which has no name of its own.
#[test]
fn a_pinned_defringe_names_its_steps_as_in_its_panel() {
    let mut harness = harness(|e| {
        e.view.favorites.toggle(Favorite::Defringe(0));
        e.view.favorites.show(true);
    });
    nudge(&mut harness, "Purple Amount");
    assert_eq!(last_step(editor(&harness)), "Defringe Purple Amount");
    nudge(&mut harness, "Purple Hue upper end");
    assert_eq!(last_step(editor(&harness)), "Defringe");
}

/// Turning the photo from Favorites is an Orientation step, not a Crop.
#[test]
fn turning_the_photo_from_favorites_names_the_step_orientation() {
    let mut harness = harness(|e| {
        e.view.favorites.toggle(Favorite::Orientation);
        e.view.favorites.show(true);
    });
    harness.get_by_label("Rotate right").click();
    harness.run_steps(2);
    let e = editor(&harness);
    assert_eq!(e.core.document.edit.recipe().rotation, 1);
    assert_eq!(last_step(e), "Orientation");
}

/// A control the photo can't use stays pinned, disabled, and says why.
#[test]
fn a_pinned_control_the_photo_cannot_use_says_why() {
    let mut harness = harness(|e| {
        attach_test_image(
            e,
            Metadata {
                monochrome: true,
                ..photo()
            },
        );
        for favorite in [
            Favorite::Setting(ParameterId::Temperature),
            Favorite::Hsl {
                band: 1,
                channel: 2,
            },
            Favorite::Gray(1),
            Favorite::ProfileAmount,
        ] {
            e.view.favorites.toggle(favorite);
        }
        e.view.favorites.show(true);
    });
    harness.get_by_label("This photo's profile has no Amount.");
    harness.get_by_label("A monochrome photo has no white balance.");
    harness.get_by_label("Applies in black & white only.");
    assert!(harness.get_by_label("Temp").accesskit_node().is_disabled());
    assert!(
        harness
            .get_by_label("B&W Orange")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        !harness
            .get_by_label("Orange Luminance")
            .accesskit_node()
            .is_disabled()
    );
    nudge(&mut harness, "B&W Orange");
    assert_eq!(
        editor(&harness)
            .core
            .document
            .edit
            .recipe()
            .effects
            .gray_mix,
        [0.; 8]
    );
}

/// Every pinnable control draws in Favorites under its own name.
#[test]
fn every_pinnable_control_draws_in_favorites() {
    let harness = harness(|e| {
        for section in catalog() {
            for favorite in section.favorites {
                e.view.favorites.toggle(favorite);
            }
        }
        e.view.favorites.show(true);
    });
    for section in catalog() {
        for favorite in section.favorites {
            // Basic's Saturation and Refine's under the pinned curves share a
            // name; Orientation's row and the curves are known by their buttons.
            let name = match favorite {
                Favorite::Orientation => "Rotate left".into(),
                Favorite::ToneCurve => "Parametric".into(),
                Favorite::Defringe(0) => "Purple Amount".into(),
                Favorite::Defringe(_) => "Green Amount".into(),
                _ => label(favorite),
            };
            assert!(harness.query_all_by_label(&name).next().is_some(), "{name}");
        }
    }
}

/// A row's menu opens only where the row shows: not where it is scrolled out
/// of view.
#[test]
fn a_row_menu_opens_only_where_the_row_shows() {
    let ctx = egui::Context::default();
    let row = egui::Rect::from_min_size(egui::pos2(0., 80.), egui::vec2(200., 40.));
    let frame = |events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400., 400.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_clip_rect(egui::Rect::from_min_max(
                    egui::Pos2::ZERO,
                    egui::pos2(400., 100.),
                ));
                crate::app::ui::widgets::row_context_menu(ui, row, "row", |ui| {
                    ui.label("Menu");
                });
            },
        );
        output.textures_delta.clear();
    };
    let click = |at: egui::Pos2| {
        [true, false].map(|pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        })
    };
    frame(vec![]);
    for events in click(egui::pos2(20., 110.)) {
        frame(events);
    }
    frame(vec![]);
    assert!(
        !egui::Popup::is_any_open(&ctx),
        "opened where the row is hidden"
    );
    for events in click(egui::pos2(20., 90.)) {
        frame(events);
    }
    frame(vec![]);
    assert!(egui::Popup::is_any_open(&ctx));
}

fn favorites_shot(name: &str, height: f32, setup: impl FnOnce(&mut Editor)) {
    shots::shot(
        name,
        egui::Vec2::new(356., height),
        |e, _| {
            attach_test_image(e, photo());
            e.view.histogram_shown = false;
            e.view.favorites.show(true);
            setup(e);
        },
        draw_panel,
    );
}

fn draw_panel(e: &mut Editor, ctx: &egui::Context) {
    egui::Panel::right("shot-rail-wrap")
        .resizable(false)
        .exact_size(356.)
        .frame(egui::Frame::new())
        .show(
            &mut egui::Ui::new(
                ctx.clone(),
                egui::Id::new("shot-root"),
                egui::UiBuilder::new().max_rect(ctx.content_rect()),
            ),
            |ui| {
                e.develop_rail_edge(ui);
                e.develop_right_panel(ui);
            },
        );
}

#[test]
fn shots_favorites() {
    favorites_shot("favorites_empty", 420., |_| {});
    favorites_shot("favorites_pinned", 1500., |e| {
        for favorite in [
            Favorite::Orientation,
            Favorite::Setting(ParameterId::Exposure),
            Favorite::Setting(ParameterId::Highlights),
            Favorite::Setting(ParameterId::Shadows),
            Favorite::ToneCurve,
            Favorite::Setting(ParameterId::VignetteAmount),
            Favorite::Setting(ParameterId::LensVignetteMidpoint),
            Favorite::Hsl {
                band: 1,
                channel: 2,
            },
            Favorite::Gray(1),
        ] {
            e.view.favorites.toggle(favorite);
        }
        let r = e.core.document.edit.setup_mut();
        r.exposure = 0.65;
        r.highlights = -0.35;
        r.effects.vignette = -0.25;
        r.panels.set(Panel::Effects, PanelState::Off);
    });
    favorites_shot("favorites_customize", 640., |e| {
        for favorite in [
            Favorite::Orientation,
            Favorite::Setting(ParameterId::Exposure),
            Favorite::ToneCurve,
            Favorite::Setting(ParameterId::VignetteAmount),
        ] {
            e.view.favorites.toggle(favorite);
        }
        e.view.favorites.customizing = true;
    });
    favorites_shot("favorites_customize_filtered", 480., |e| {
        e.view.favorites.customizing = true;
        e.view.favorites.filter = "lum".into();
    });
    favorites_shot("favorites_customize_no_match", 300., |e| {
        e.view.favorites.customizing = true;
        e.view.favorites.filter = "zzz".into();
    });
}

/// The menus: a slider's in Edit, and a pinned one's in Favorites.
#[test]
fn shots_favorites_menus() {
    for (name, favorites, slider) in [
        ("favorites_pin_menu", false, "Exposure"),
        ("favorites_item_menu", true, "Vignette Amount"),
    ] {
        shots::shot_after(
            name,
            egui::Vec2::new(356., 520.),
            |e, _| {
                attach_test_image(e, photo());
                e.view.histogram_shown = false;
                e.view
                    .favorites
                    .toggle(Favorite::Setting(ParameterId::Exposure));
                e.view
                    .favorites
                    .toggle(Favorite::Setting(ParameterId::VignetteAmount));
                e.view.favorites.show(favorites);
            },
            draw_panel,
            |harness| {
                let row = harness.get_by_label(slider).rect();
                right_click(harness, egui::pos2(row.left() + 4., row.center().y));
            },
        );
    }
}
