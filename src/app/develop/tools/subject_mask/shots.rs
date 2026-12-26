//! Shots of Object masks in the Masking drawer ([`crate::app::ui::shots`]):
//! its tile and menu entries, waiting for the first part (for a new mask,
//! for a mask's Intersect, and after a part found nothing), and an Object
//! of several parts selected, its parts picked on the photo.
use super::*;
use crate::app::develop::state::Tool;
use crate::app::develop::tools::mask_tool::panel_shots::{WIDTH, draw_drawer};
use crate::app::extensions::Host;
use crate::app::ui::shots;
use crate::camera_data::{CameraImage, Metadata};
use crate::model::masks::BitmapSource;
use eframe::egui;
use std::path::PathBuf;

/// A catalog holding one photo, for the drawer to offer AI masks on it.
struct Catalog {
    dir: tempfile::TempDir,
    catalog: PathBuf,
    photo: PathBuf,
}
fn catalog() -> Catalog {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"shot").unwrap();
    let catalog = dir.path().join("shots.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog).unwrap();
    c.add_folder(&photos).unwrap();
    Catalog {
        dir,
        catalog,
        photo,
    }
}

/// `e` in Masking on the catalog's photo, with the bundled AI masks
/// extension loaded (its program is never started: nothing is sent).
fn ready(e: &mut Editor, ctx: &egui::Context, c: &Catalog) {
    e.core.module = crate::app::Module::Develop;
    e.view.set_tool(Tool::Mask);
    let library = crate::app::library::Library::load(&c.catalog, ctx.clone()).unwrap();
    e.core.document.catalog_photo = Some(library.session.photos()[0].id);
    e.set_library(library);
    e.core.document.opened_at(c.photo.clone());
    e.core.document.set_image(image());
    let launch = rawmakase_extensions::session::Launch {
        program: PathBuf::from("rawmakase-ai-masks"),
        args: Vec::new(),
        dir: PathBuf::new(),
        env: Vec::new(),
        log: PathBuf::new(),
    };
    e.core.extensions = Host::with_bundled_for_tests(
        &c.dir
            .path()
            .join(format!("data-{}", e.core.document.load_id())),
        rawmakase_ai_masks::ID,
        launch,
        rawmakase_extensions::session::QUEUE,
    );
}
fn image() -> Arc<CameraImage> {
    let metadata = Metadata {
        width: 8,
        height: 6,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    Arc::new(CameraImage {
        recovered: Default::default(),
        width: 8,
        height: 6,
        pixels: vec![[0.3; 3]; 48].into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}

/// The Object tile's request, for `target`.
fn object(e: &Editor, target: Target) -> Request {
    let (generator, _) = e
        .core
        .extensions
        .mask_tiles()
        .into_iter()
        .find(|(o, _)| o.name == "Object")
        .expect("the Object tile");
    Request { generator, target }
}
/// An Object raster component, combined with `op`.
fn object_part(op: MaskOp) -> MaskComponent {
    let mut c = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
        id: "shot".into(),
        width: 8,
        height: 6,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_OBJECT.into(),
            model: "shot".into(),
            input: "shot".into(),
        }),
    }));
    c.op = op;
    c
}
fn linear() -> MaskComponent {
    MaskComponent::new(MaskShape::Linear {
        from: [0.5, 0.2],
        to: [0.5, 0.6],
    })
}
/// Masks a photo might have: a sky gradient, and windows picked as one
/// Object component of three parts.
fn masks() -> Vec<MaskGroup> {
    vec![
        MaskGroup {
            name: "Sky".into(),
            components: vec![linear()],
            ..Default::default()
        },
        MaskGroup {
            name: "Windows".into(),
            components: vec![object_part(MaskOp::Add)],
            ..Default::default()
        },
    ]
}
/// Picking parts of mask 1: three windows, its one component.
fn picking_windows(e: &mut Editor) {
    e.change_edit(None, |r| r.masks = masks());
    e.select_mask(Some(1), Some(0));
    let mask = e.core.document.edit.mask_id(1).unwrap();
    let request = object(e, Target::Regenerate { mask, component: 0 });
    let mut prompting = Prompting::parts(request, Some((mask, 0)));
    {
        let parts = &mut prompting.parts;
        parts.mask = Some(mask);
        parts.made = Some(Made {
            component: 0,
            op: MaskOp::Add,
            invert: false,
        });
        for n in 0..3 {
            parts.parts.push(Part {
                raster: "shot".into(),
                given: format!("shot/{n}"),
                remove: false,
            });
        }
        // Picking found these parts for the component's raster, which the
        // shot can't resolve to split.
        parts.seen.push(("shot".into(), parts.parts.clone()));
    }
    e.selection.prompting = Some(prompting);
}

fn drawer(c: &Catalog, name: &str, height: f32, setup: impl FnOnce(&mut Editor)) {
    shots::shot(
        name,
        egui::Vec2::new(WIDTH + 20., height),
        |e, ctx| {
            ready(e, ctx, c);
            setup(e);
        },
        move |e, ctx| draw_drawer(e, ctx, height),
    );
}
fn drawer_clicking(
    c: &Catalog,
    name: &str,
    height: f32,
    labels: &[&str],
    setup: impl FnOnce(&mut Editor),
) {
    shots::shot_clicking(
        name,
        egui::Vec2::new(WIDTH + 20., height),
        labels,
        None,
        |e, ctx| {
            ready(e, ctx, c);
            setup(e);
        },
        move |e, ctx| draw_drawer(e, ctx, height),
    );
}

#[test]
fn shots_object_masks() {
    let c = catalog();
    drawer(&c, "object-tiles", 480., |_| {});
    drawer(&c, "object-tiles-disabled", 500., |e| {
        e.core.library = None;
    });
    drawer_clicking(&c, "object-create-menu", 760., &["Create New Mask"], |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(0), Some(0));
    });
    drawer_clicking(&c, "object-subtract-menu", 900., &["Subtract"], |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(0), Some(0));
    });
    drawer(&c, "object-waiting", 520., |e| {
        e.change_edit(None, |r| r.masks = masks()[..1].to_vec());
        e.select_mask(None, None);
        let request = object(e, Target::NewMask);
        e.selection.prompting = Some(Prompting::parts(request, None));
    });
    drawer(&c, "object-waiting-intersect", 560., |e| {
        e.change_edit(None, |r| r.masks = masks()[..1].to_vec());
        e.select_mask(Some(0), Some(0));
        let mask = e.core.document.edit.mask_id(0).unwrap();
        let request = object(
            e,
            Target::Component {
                mask,
                op: MaskOp::Intersect,
            },
        );
        e.selection.prompting = Some(Prompting::parts(request, Some((mask, 0))));
    });
    drawer(&c, "object-waiting-failed", 560., |e| {
        e.change_edit(None, |r| r.masks = masks()[..1].to_vec());
        e.select_mask(None, None);
        let request = object(e, Target::NewMask);
        e.selection.prompting = Some(Prompting::parts(request.clone(), None));
        e.selection.failure = Some(Failed {
            request,
            failure: Failure::NothingThere,
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            input: None,
            aimed: true,
            join: None,
            viewport: None,
            candidate: None,
            edge: None,
        });
    });
    drawer(&c, "object-picking", 760., picking_windows);
    drawer(&c, "object-picking-deselect", 760., |e| {
        picking_windows(e);
        e.selection.deselect = true;
    });
    drawer(&c, "subject-selected", 620., |e| {
        let mut subject = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
            id: "shot".into(),
            width: 8,
            height: 6,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: crate::model::masks::FEATURE_SUBJECT.into(),
                model: "shot".into(),
                input: "shot".into(),
            }),
        }));
        subject.op = MaskOp::Add;
        e.change_edit(None, |r| {
            r.masks = vec![MaskGroup {
                name: "Subject".into(),
                components: vec![subject],
                ..Default::default()
            }];
        });
        e.select_mask(Some(0), Some(0));
    });
    drawer(&c, "selection-running", 520., |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(1), Some(0));
        let request = object(e, Target::NewMask);
        e.selection.pending = Some(Pending {
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            aimed: true,
            input: None,
            join: None,
            viewport: None,
            candidate: None,
            edge: None,
            edge_open: false,
            anchor_bounds: None,
            cached_input: None,
            job_id: None,
            custom_name: None,
            request,
            call: Call {
                load: e.core.document.load_id(),
                generation: 1,
                cancel: Arc::new(AtomicBool::new(false)),
                lifecycle: 0,
                phase: Phase::Preparing,
            },
        });
    });
    drawer(&c, "selection-failed", 520., |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(0), Some(0));
        let request = object(e, Target::NewMask);
        e.selection.failure = Some(Failed {
            request,
            failure: Failure::Failed("the model worker stopped unexpectedly".into()),
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            input: None,
            aimed: false,
            join: None,
            viewport: None,
            candidate: None,
            edge: None,
        });
    });
    drawer(&c, "selection-failed-no-subject", 540., |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(0), Some(0));
        let (generator, _) = e
            .core
            .extensions
            .mask_tiles()
            .into_iter()
            .find(|(o, _)| o.name == "Subject")
            .expect("the Subject tile");
        let request = Request {
            generator,
            target: Target::NewMask,
        };
        e.selection.failure = Some(Failed {
            request,
            failure: Failure::NoSubject,
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            input: None,
            aimed: false,
            join: None,
            viewport: None,
            candidate: None,
            edge: None,
        });
    });
    drawer(&c, "selection-setup", 560., |e| {
        e.change_edit(None, |r| r.masks = masks());
        e.select_mask(Some(0), Some(0));
        let request = object(e, Target::NewMask);
        e.selection.prompt = Some(Prompt::Setup {
            request,
            setup: NeedsSetup {
                what: "the Object selection model".into(),
                bytes: 176_000_000,
            },
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            then: Resume::Aim,
        });
    });
}

/// Floating candidate scope & Refine Edge popup over a mock photo area:
/// three-level, two-level, single-scope, and open Refine Edge popover states.
#[test]
fn shots_object_scope_popup() {
    use rawmakase_extensions::protocol::method::{MaskEdge, MaskEdgeMode};
    let make_pick =
        |candidate: Option<u8>, candidates: u8, edge: MaskEdge, edge_open: bool, bounds| LastPick {
            raster: "shot".into(),
            input: rawmakase_extensions::protocol::viewer::ViewerInput::Prompt {
                clicks: Vec::new(),
                bounds: None,
            },
            viewport: None,
            join: Join::alone(),
            candidate,
            candidates,
            edge,
            applied_edge: edge,
            asked_edge: edge,
            edge_open,
            bounds,
            cached_input: None,
        };
    let cases = [
        (
            "object-scope-popup-3-tight",
            egui::vec2(260., 180.),
            [0.25, 0.2, 0.75, 0.58],
            Some(0u8),
            3u8,
            MaskEdge::default(),
            false,
        ),
        (
            "object-scope-popup-3-medium",
            egui::vec2(260., 180.),
            [0.25, 0.2, 0.75, 0.58],
            Some(1),
            3,
            MaskEdge::default(),
            false,
        ),
        (
            "object-scope-popup-3-broad",
            egui::vec2(260., 180.),
            [0.25, 0.2, 0.75, 0.58],
            Some(2),
            3,
            MaskEdge::default(),
            false,
        ),
        (
            "object-scope-popup-2-tight",
            egui::vec2(260., 180.),
            [0.25, 0.2, 0.75, 0.58],
            Some(0),
            2,
            MaskEdge::default(),
            false,
        ),
        (
            "object-scope-popup-1-edge-only",
            egui::vec2(260., 180.),
            [0.25, 0.2, 0.75, 0.58],
            None,
            1,
            MaskEdge::default(),
            false,
        ),
        (
            "object-scope-popup-edge-open-default",
            egui::vec2(300., 340.),
            [0.25, 0.06, 0.75, 0.28],
            Some(1),
            3,
            MaskEdge::default(),
            true,
        ),
        (
            "object-scope-popup-edge-open-crisp",
            egui::vec2(300., 340.),
            [0.25, 0.06, 0.75, 0.28],
            Some(1),
            3,
            MaskEdge {
                mode: MaskEdgeMode::Crisp,
                shift: -0.25,
                feather: 0.30,
            },
            true,
        ),
        (
            "object-scope-popup-edge-open-low-mask",
            egui::vec2(520., 340.),
            [0.10, 0.45, 0.42, 0.80],
            Some(1),
            3,
            MaskEdge::default(),
            true,
        ),
    ];
    for (name, size, bounds, candidate, candidates, edge, edge_open) in cases {
        let hover = egui::pos2(size.x * 0.5, size.y * 0.25);
        shots::shot_hovering(
            name,
            size,
            Some(hover),
            |_, _| {},
            move |_, ctx| {
                let mut pick = make_pick(candidate, candidates, edge, edge_open, bounds);
                egui::Area::new(egui::Id::new("scope-shot-stage"))
                    .fixed_pos(egui::Pos2::ZERO)
                    .show(ctx, |ui| {
                        let (clip, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        ui.painter()
                            .rect_filled(clip, 0., egui::Color32::from_rgb(48, 52, 58));
                        let to_screen = |p: [f32; 2]| {
                            egui::pos2(
                                clip.left() + p[0] * clip.width(),
                                clip.top() + p[1] * clip.height(),
                            )
                        };
                        let mask_rect = egui::Rect::from_min_max(
                            to_screen([bounds[0], bounds[1]]),
                            to_screen([bounds[2], bounds[3]]),
                        );
                        ui.painter().rect_filled(
                            mask_rect,
                            6.,
                            egui::Color32::from_rgba_unmultiplied(215, 70, 65, 110),
                        );
                        super::ui::draw_scope_popup(ui, clip, &mut pick, &to_screen);
                    });
            },
        );
    }
}

/// With no masks yet, the four bundled AI mask tiles form a balanced 2×2 grid
/// above the five full-width manual tool rows.
#[test]
fn empty_mask_panel_lays_out_ai_tiles_in_two_columns_above_manual_rows() {
    use egui_kittest::kittest::Queryable;
    let c = catalog();
    let height = 480.;
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(WIDTH + 20., height))
        .build_ui_state(
            move |ui, e: &mut Option<Editor>| {
                let ctx = ui.ctx();
                let e = e.get_or_insert_with(|| {
                    let mut editor = Editor::with_context(
                        ctx,
                        None,
                        crate::app::preferences::session::Session::default(),
                        None,
                    );
                    ready(&mut editor, ctx, &c);
                    editor
                });
                draw_drawer(e, ctx, height);
            },
            None,
        );
    h.run_steps(4);

    let subject = h.get_by_label("Select Subject").rect();
    let sky = h.get_by_label("Select Sky").rect();
    let background = h.get_by_label("Select Background").rect();
    let object = h.get_by_label("Select Object").rect();

    // Row 1 (Subject, Background) and Row 2 (Object, Sky) align into a 2×2 grid.
    assert!((subject.top() - background.top()).abs() < 0.5);
    assert!((subject.height() - background.height()).abs() < 0.5);
    assert!((subject.width() - background.width()).abs() < 0.5);
    assert!(subject.right() < background.left());

    assert!((object.top() - sky.top()).abs() < 0.5);
    assert!((object.left() - subject.left()).abs() < 0.5);
    assert!((object.right() - subject.right()).abs() < 0.5);
    assert!((sky.left() - background.left()).abs() < 0.5);
    assert!((sky.right() - background.right()).abs() < 0.5);
    assert!(subject.bottom() < object.top());

    // The five manual tools stack cleanly underneath, aligned and equal-sized.
    let manual: Vec<_> = [
        "New Brush mask",
        "New Linear Gradient mask",
        "New Radial Gradient mask",
        "New Color Range mask",
        "New Luminance Range mask",
    ]
    .into_iter()
    .map(|label| h.get_by_label(label).rect())
    .collect();
    assert!(object.bottom() < manual[0].top());
    for pair in manual.windows(2) {
        assert!((pair[0].left() - pair[1].left()).abs() < 0.5);
        assert!((pair[0].right() - pair[1].right()).abs() < 0.5);
        assert!((pair[0].height() - pair[1].height()).abs() < 0.5);
        assert!(pair[0].bottom() < pair[1].top());
    }
}

/// Finding an object renders its progress in the `MASKING` header band so the
/// mask list and controls underneath never shift down.
#[test]
fn running_selection_does_not_shift_mask_list() {
    use egui_kittest::kittest::Queryable;
    let c = catalog();
    let height = 520.;
    let measure = |running: bool| {
        let c = &c;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::Vec2::new(WIDTH + 20., height))
            .build_ui_state(
                move |ui, e: &mut Option<Editor>| {
                    let ctx = ui.ctx();
                    let e = e.get_or_insert_with(|| {
                        let mut editor = Editor::with_context(
                            ctx,
                            None,
                            crate::app::preferences::session::Session::default(),
                            None,
                        );
                        ready(&mut editor, ctx, c);
                        editor.change_edit(None, |r| r.masks = masks());
                        editor.select_mask(Some(1), Some(0));
                        if running {
                            let request = object(&editor, Target::NewMask);
                            editor.selection.pending = Some(Pending {
                                guard: Guard::of(&editor.core.document.edit, Target::NewMask),
                                aimed: true,
                                input: None,
                                join: None,
                                viewport: None,
                                candidate: None,
                                edge: None,
                                edge_open: false,
                                anchor_bounds: None,
                                cached_input: None,
                                job_id: None,
                                custom_name: None,
                                request,
                                call: Call {
                                    load: editor.core.document.load_id(),
                                    generation: 1,
                                    cancel: Arc::new(AtomicBool::new(false)),
                                    lifecycle: 0,
                                    phase: Phase::Preparing,
                                },
                            });
                        }
                        editor
                    });
                    draw_drawer(e, ctx, height);
                },
                None,
            );
        h.run_steps(4);
        let mask_row = h.get_by_label("Windows").rect();
        if running {
            assert!(h.query_by_label("Cancel").is_some());
        }
        mask_row.top()
    };
    let idle_top = measure(false);
    let running_top = measure(true);
    assert!(
        (idle_top - running_top).abs() < 0.5,
        "mask list shifted while running: idle={idle_top}, running={running_top}"
    );
}

#[test]
fn edge_popover_avoids_covering_low_and_corner_masks() {
    let clip = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
    let panel = egui::vec2(224., 180.);
    let pill = |mask: egui::Rect| {
        egui::Rect::from_min_size(
            egui::pos2(
                (mask.center().x - 60.).clamp(8., 800. - 128.),
                (mask.bottom() + 10.).clamp(8., 600. - 40.),
            ),
            egui::vec2(120., 32.),
        )
    };
    let cases = [
        // Upper-center object: fits cleanly below the pill.
        egui::Rect::from_min_max(egui::pos2(300., 60.), egui::pos2(500., 220.)),
        // Lower-center object: no room below; moves beside the mask instead of on top.
        egui::Rect::from_min_max(egui::pos2(260., 320.), egui::pos2(460., 530.)),
        // Lower-right object: moves to the left of the mask.
        egui::Rect::from_min_max(egui::pos2(560., 340.), egui::pos2(760., 540.)),
        // Wide object along the bottom: moves above the mask.
        egui::Rect::from_min_max(egui::pos2(40., 360.), egui::pos2(760., 540.)),
    ];
    for mask in cases {
        let p = pill(mask);
        let pos = super::ui::place_edge_popover(clip, mask, p, panel, 8.);
        let rect = egui::Rect::from_min_size(pos, panel);
        assert!(clip.contains_rect(rect), "outside clip: {rect:?}");
        assert!(
            !rect.intersects(mask),
            "popover {rect:?} covered mask {mask:?}"
        );
        assert!(!rect.intersects(p), "popover {rect:?} covered pill {p:?}");
    }
}
