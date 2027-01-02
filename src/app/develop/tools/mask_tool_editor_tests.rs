//! Editor tests of `mask_tool`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata};
use eframe::egui::{Pos2, Rect};
use std::sync::Arc;

#[test]
fn a_mask_brush_paints_live_and_preserves_the_overlay_choice() {
    use crate::app::worker::Overlay;
    use crate::model::masks::MaskShape;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.2; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut editor, vec![]);
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Brush, None)
    });
    let steps = editor.core.document.edit.history().steps().0.len();
    assert!(
        editor.mask_overlay_on(),
        "a new brush mask shows until it is adjusted"
    );
    assert!(matches!(editor.overlay(), Overlay::Mask { index: 0, .. }));
    let points = |editor: &Editor| match &editor.core.document.edit.recipe().masks[0].components[0]
        .shape
    {
        MaskShape::Brush { strokes } => strokes.iter().map(|s| s.points.len()).collect::<Vec<_>>(),
        shape => panic!("{shape:?}"),
    };
    let (a, b) = (Pos2::new(20., 100.), Pos2::new(180., 100.));
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    let mut painted = 0;
    for k in 1..=8 {
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 8.)],
        );
        // Mid-stroke, the photo already has the stroke so far, with the
        // default overlay still enabled.
        let now = points(&editor);
        assert_eq!(now.len(), 1, "one stroke while painting");
        assert!(now[0] >= painted);
        painted = now[0];
        assert!(matches!(editor.overlay(), Overlay::Mask { index: 0, .. }));
    }
    assert!(painted > 3, "{painted}");
    // Still one step to come, once the stroke ends.
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), vec![painted]);
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps + 1
    );
    // The overlay stays once the stroke ends, until O hides it.
    assert!(matches!(editor.overlay(), Overlay::Mask { index: 0, .. }));
    let o = egui::Event::Key {
        key: egui::Key::O,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    in_edit_frame(&ctx, &mut editor, |editor| {
        ctx.input_mut(|i| i.events.push(o));
        editor.mask_keys(&ctx);
    });
    assert_eq!(editor.overlay(), Overlay::None);
    // Further strokes start away from the mask's pin, which a drag would move.
    let (a, b) = (Pos2::new(20., 140.), Pos2::new(180., 140.));
    // An Undo while painting takes back the stroke so far and ends the painting.
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) * 0.5)],
    );
    assert_eq!(points(&editor).len(), 2);
    assert!(!editor.mask_overlay_on(), "painting must preserve O off");
    assert_eq!(editor.overlay(), Overlay::None);
    in_edit_frame(&ctx, &mut editor, |editor| editor.undo());
    frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), vec![painted]);
    // So does an Undo with the pointer held still: a Redo then brings the stroke back
    // as far as it was painted, and the drag that goes on paints no more of it.
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) * 0.5)],
    );
    let partial = points(&editor);
    assert_eq!(partial.len(), 2);
    in_edit_frame(&ctx, &mut editor, |editor| editor.undo());
    frame(&mut editor, vec![]);
    in_edit_frame(&ctx, &mut editor, |editor| editor.redo());
    assert_eq!(points(&editor), partial);
    frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), partial);
    // Or Undo and Redo in one frame, before the photo is drawn again.
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) * 0.5)],
    );
    let partial = points(&editor);
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.undo();
        editor.redo();
    });
    assert_eq!(points(&editor), partial);
    frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), partial);
    // Space taking over mid-stroke ends it: once Space is let go, the drag that goes
    // on paints nothing more into it.
    let space = |pressed| egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) * 0.25)],
    );
    let started = points(&editor);
    assert_eq!(started.len(), partial.len() + 1);
    frame(&mut editor, vec![space(true)]);
    frame(&mut editor, vec![space(false)]);
    frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), started);
    // Repeated painting and erasing keep the explicit overlay choice (#697).
    for (brush, overlay) in [(0, false), (2, false), (2, true)] {
        editor.view.masking.set_brush(brush);
        editor.view.masking.overlay_choice = Some(overlay);
        let count = points(&editor).len();
        let (a, b) = (Pos2::new(40., 60.), Pos2::new(160., 60.));
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(a), button(a, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
        assert_eq!(points(&editor).len(), count + 1);
        assert_eq!(editor.mask_overlay_on(), overlay);
        assert_eq!(matches!(editor.overlay(), Overlay::Mask { .. }), overlay);
        frame(&mut editor, vec![button(b, false)]);
        assert_eq!(editor.mask_overlay_on(), overlay);
        let MaskShape::Brush { strokes } =
            &editor.core.document.edit.recipe().masks[0].components[0].shape
        else {
            unreachable!()
        };
        assert_eq!(strokes.last().unwrap().erase, brush == 2);
    }
    editor.core.document.edit.recipe().validate().unwrap();
}

#[test]
fn dragging_a_mask_pin_moves_the_mask() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.2; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut editor, vec![]);
    // A brush mask with a stroke, and a radial gradient added to it.
    let stroke = crate::model::masks::BrushStroke {
        points: vec![[0.3, 0.3], [0.5, 0.3]].into(),
        radius: 0.05,
        feather: 0.5,
        flow: 1.,
        density: 1.,
        erase: false,
        auto_mask: false,
    };
    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    let mut radial = MaskComponent::new(MaskShape::Radial {
        center: [0.7, 0.7],
        radii: [0.1, 0.1],
        angle: 0.,
        feather: 0.5,
    });
    radial.op = crate::model::masks::MaskOp::Add;
    editor.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![
                MaskComponent::new(MaskShape::Brush {
                    strokes: vec![stroke],
                }),
                radial,
            ],
            ..Default::default()
        });
    });
    editor.select_mask(Some(0), Some(0));
    frame(&mut editor, vec![]);
    let steps = editor.core.document.edit.history().steps().0.len();
    // Over the pin, the mask's overlay shows though Show Overlay is off; it goes when
    // the pointer leaves.
    editor.view.masking.overlay_choice = Some(false);
    assert!(!editor.mask_overlay_on());
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(Pos2::new(62., 61.))],
    );
    assert!(matches!(
        editor.overlay(),
        crate::app::worker::Overlay::Mask { index: 0, .. }
    ));
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(Pos2::new(150., 40.))],
    );
    assert_eq!(editor.overlay(), crate::app::worker::Overlay::None);
    // The pin sits on the stroke's first dab; dragging it by a tenth of the photo
    // moves every part of the mask with it, as one step.
    let (a, b) = (Pos2::new(60., 60.), Pos2::new(80., 80.));
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    for k in 1..=4 {
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 4.)],
        );
    }
    frame(&mut editor, vec![button(b, false)]);
    let m = &editor.core.document.edit.recipe().masks[0];
    let near = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).abs() < 0.01 && (p[1] - q[1]).abs() < 0.01;
    let MaskShape::Brush { strokes } = &m.components[0].shape else {
        panic!()
    };
    assert!(
        near(strokes[0].points[0], [0.4, 0.4]),
        "{:?}",
        strokes[0].points
    );
    assert!(
        near(strokes[0].points[1], [0.6, 0.4]),
        "{:?}",
        strokes[0].points
    );
    let MaskShape::Radial { center, .. } = m.components[1].shape else {
        panic!()
    };
    assert!(near(center, [0.8, 0.8]), "{center:?}");
    assert_eq!(strokes.len(), 1, "the drag painted nothing");
    assert_eq!(editor.selected_mask(), Some(0));
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps + 1
    );
    assert!(!editor.view.zoom.on);
    // With its brush selected, as after painting, the pin still moves the mask.
    assert!(editor.mask_brush_shown());
    let c = Pos2::new(80., 100.);
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(b), button(b, true)],
    );
    for k in 1..=4 {
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(b + (c - b) * k as f32 / 4.)],
        );
    }
    frame(&mut editor, vec![button(c, false)]);
    let MaskShape::Brush { strokes } =
        &editor.core.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!()
    };
    assert_eq!(strokes.len(), 1, "the drag painted nothing");
    assert!(
        near(strokes[0].points[0], [0.4, 0.5]),
        "{:?}",
        strokes[0].points
    );
    // Undo, Space or deleting the mask while moving it ends the move: the drag that
    // goes on moves nothing.
    let space = |pressed| egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let pin = c;
    let d = Pos2::new(120., 120.);
    let base = editor.core.document.edit.recipe().masks[0].clone();
    for interruption in 0..5 {
        // The mask with its pin at `pin`, and a second like it, which a Delete moves
        // into its place.
        let mut other = base.clone();
        other.name = "Other".into();
        editor.change_edit(None, |r| r.masks = vec![base.clone(), other]);
        editor.select_mask(None, None);
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(pin), button(pin, true)],
        );
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(pin + Vec2::new(4., 4.))],
        );
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(pin + Vec2::new(8., 8.))],
        );
        match interruption {
            0 => in_edit_frame(&ctx, &mut editor, |e| e.undo()),
            1 => {
                frame(&mut editor, vec![space(true)]);
                frame(&mut editor, vec![space(false)]);
            }
            // Delete, as its key does; back where the drag started, so the mask that
            // takes its place has the same shapes as the drag last left.
            2 | 3 => {
                if interruption == 3 {
                    frame(&mut editor, vec![egui::Event::PointerMoved(pin)]);
                }
                editor.change_edit(None, |r| {
                    r.masks.remove(0);
                });
                editor.select_mask(None, None);
            }
            // K starts another mask.
            _ => in_edit_frame(&ctx, &mut editor, |e| {
                e.create_mask(crate::app::develop::tools::mask_tool::Kind::Brush, None)
            }),
        }
        let before = editor.core.document.edit.recipe().masks.clone();
        frame(&mut editor, vec![egui::Event::PointerMoved(d)]);
        frame(&mut editor, vec![button(d, false)]);
        assert_eq!(
            editor.core.document.edit.recipe().masks,
            before,
            "interruption {interruption}"
        );
    }
}

#[test]
fn masking_tool_draws_gradients_paints_brushes_and_edits_handles() {
    use crate::model::masks::MaskShape;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.2; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                if editor.view.is(crate::app::develop::state::Tool::Mask) {
                    editor.mask_keys(ui.ctx())
                }
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let drag = |editor: &mut Editor,
                frame: &mut dyn FnMut(&mut Editor, Vec<egui::Event>),
                a: Pos2,
                b: Pos2| {
        frame(editor, vec![egui::Event::PointerMoved(a), button(a, true)]);
        for k in 1..=8 {
            frame(
                editor,
                vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 8.)],
            );
        }
        frame(editor, vec![button(b, false)]);
    };
    frame(&mut editor, vec![]);
    // M, then a drag, draws a linear gradient as a new mask.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Linear, None)
    });
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(100., 40.),
        Pos2::new(100., 160.),
    );
    let masks = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(masks.len(), 1);
    let MaskShape::Linear { from, to } = masks[0].components[0].shape else {
        panic!("{:?}", masks[0].components[0].shape);
    };
    assert!(
        (from[1] - 0.2).abs() < 0.02 && (to[1] - 0.8).abs() < 0.02,
        "{from:?} {to:?}"
    );
    assert!(!editor.view.zoom.on);
    // Dragging its end handle moves only that end, and only across the
    // gradient, as Lightroom's outer lines do.
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(100., 160.),
        Pos2::new(140., 170.),
    );
    let MaskShape::Linear { from: f2, to: t2 } =
        editor.core.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!()
    };
    assert_eq!(f2, from);
    assert!(
        (t2[0] - 0.5).abs() < 0.02 && (t2[1] - 0.85).abs() < 0.02,
        "{t2:?}"
    );
    // Shift+M makes a radial gradient; K a brush that paints.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Radial, None)
    });
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(60., 60.),
        Pos2::new(90., 80.),
    );
    assert!(matches!(
        editor.core.document.edit.recipe().masks[1].components[0].shape,
        MaskShape::Radial { radii, .. } if (radii[0] - 0.15).abs() < 0.02 && (radii[1] - 0.1).abs() < 0.02
    ));
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Brush, None)
    });
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(20., 180.),
        Pos2::new(180., 180.),
    );
    let MaskShape::Brush { strokes } =
        &editor.core.document.edit.recipe().masks[2].components[0].shape
    else {
        panic!()
    };
    assert_eq!(strokes.len(), 1);
    assert!(strokes[0].points.len() > 3);
    // Add a subtracted brush to the brush mask, then delete the mask with Delete.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(
            crate::app::develop::tools::mask_tool::Kind::Brush,
            Some(crate::model::masks::MaskOp::Subtract),
        )
    });
    assert_eq!(
        editor.core.document.edit.recipe().masks[2].components.len(),
        2
    );
    frame(
        &mut editor,
        vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 2);
    editor.core.document.edit.recipe().validate().unwrap();
    // The whole editor draws the Masking and Remove drawers without disturbing edits.
    editor.select_mask(Some(0), Some(0));
    let saved = editor.core.document.edit.recipe().clone();
    for tool in [
        crate::app::develop::state::Tool::Mask,
        crate::app::develop::state::Tool::Remove,
        crate::app::develop::state::Tool::Crop,
    ] {
        editor.view.set_tool(tool);
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 900.))),
                    ..Default::default()
                },
                |ui| editor.draw(ui),
            );
            output.textures_delta.clear();
        }
    }
    assert_eq!(*editor.core.document.edit.recipe(), saved);
}

/// While a mask's overlay shows, the view renders without the SDR rendition's
/// sliders: the overlay is read from the rendered pixels, and a range mask selects
/// from the rendition without them, so the overlay shows what the mask selects. With
/// no overlay, the SDR rendition renders them.
#[test]
fn a_mask_overlay_renders_the_rendition_its_ranges_select_from() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.document.edit.setup_mut().hdr.enabled = true;
    editor.core.document.edit.setup_mut().hdr.sdr.brightness = 0.5;
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Brush, None)
    });
    assert!(matches!(
        editor.overlay(),
        crate::app::worker::Overlay::Mask { .. }
    ));
    editor.schedule_edit();
    let pending = editor.preview.pending.recipe.as_ref().unwrap();
    assert_eq!(pending.hdr.sdr, Default::default());
    assert!(pending.hdr.enabled, "only the sliders are left out");
    editor.view.masking.overlay_choice = Some(false);
    editor.schedule_edit();
    let pending = editor.preview.pending.recipe.as_ref().unwrap();
    assert_eq!(pending.hdr.sdr.brightness, 0.5);
}

/// The range pickers sample the rendition a range mask selects from, without the SDR
/// rendition's sliders: the color they read is the same with them as without.
#[test]
fn the_range_pickers_sample_without_the_sdr_rendition_sliders() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.document.edit.setup_mut().hdr.enabled = true;
    let rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(100.));
    let at = Pos2::new(50., 50.);
    let plain = editor.developed_lab(at, rect).ok().flatten().unwrap();
    editor.core.document.edit.setup_mut().hdr.sdr.brightness = 0.8;
    assert_eq!(
        editor.developed_lab(at, rect).ok().flatten().unwrap(),
        plain
    );
}

/// Zoomed out below Fit, a radial gradient can be created and edited with its
/// centre and handles in the backdrop outside the photo frame, and stays valid.
#[test]
fn radial_mask_can_be_drawn_and_edited_outside_a_zoomed_out_photo() {
    use crate::model::masks::MaskShape;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.2; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    // Viewport 400x400: Fit is 1.0, zoom at 0.5 draws the 200x200 photo centred
    // at [100..300, 100..300] with 100pt of backdrop on every side.
    editor.view.zoom.set(0.5);
    editor.view.zoom_key = (true, 0.5);
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let drag = |editor: &mut Editor,
                frame: &mut dyn FnMut(&mut Editor, Vec<egui::Event>),
                a: Pos2,
                b: Pos2| {
        frame(editor, vec![egui::Event::PointerMoved(a), button(a, true)]);
        for k in 1..=8 {
            frame(
                editor,
                vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 8.)],
            );
        }
        frame(editor, vec![button(b, false)]);
    };
    frame(&mut editor, vec![]);
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Radial, None)
    });
    // Start at x=50 (50pt left of the photo's left edge at x=100, i.e. u = -0.25)
    // and drag onto the photo at x=170, y=260.
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(50., 200.),
        Pos2::new(170., 260.),
    );
    let MaskShape::Radial { center, radii, .. } =
        editor.core.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!("expected a radial gradient");
    };
    assert!(
        (center[0] - (-0.25)).abs() < 0.02 && (center[1] - 0.5).abs() < 0.02,
        "{center:?}"
    );
    assert!(
        (radii[0] - 0.6).abs() < 0.02 && (radii[1] - 0.3).abs() < 0.02,
        "{radii:?}"
    );
    editor.core.document.edit.recipe().validate().unwrap();
    // Dragging the off-frame centre pin moves the radial gradient further out.
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(50., 200.),
        Pos2::new(30., 180.),
    );
    let MaskShape::Radial { center, .. } =
        editor.core.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!();
    };
    assert!(
        (center[0] - (-0.35)).abs() < 0.02 && (center[1] - 0.4).abs() < 0.02,
        "{center:?}"
    );
    editor.core.document.edit.recipe().validate().unwrap();
    // Zoomed all the way out to 6.25%, dragging across the whole viewport still
    // stays within model::masks's validation bounds.
    editor.view.zoom.set(0.0625);
    editor.view.zoom_key = (true, 0.0625);
    frame(&mut editor, vec![]);
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Radial, None)
    });
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(2., 2.),
        Pos2::new(398., 398.),
    );
    editor.core.document.edit.recipe().validate().unwrap();
    // Clicking the backdrop while Color Range is armed keeps it armed rather
    // than cancelling it without creating a mask.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Color, None)
    });
    let masks_before = editor.core.document.edit.recipe().masks.len();
    let outside = Pos2::new(10., 10.);
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(outside), button(outside, true)],
    );
    frame(&mut editor, vec![button(outside, false)]);
    assert!(
        editor.view.masking.is_placing(),
        "clicking backdrop must not cancel Color Range"
    );
    assert_eq!(editor.core.document.edit.recipe().masks.len(), masks_before);
    // A linear gradient dragged far beyond the same ±4 edge does not collapse
    // to a zero-length gradient, and pin-moving near ±4 translates rigidly.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Linear, None)
    });
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(390., 390.),
        Pos2::new(398., 398.),
    );
    let MaskShape::Linear { from, to } = editor
        .core
        .document
        .edit
        .recipe()
        .masks
        .last()
        .unwrap()
        .components[0]
        .shape
    else {
        panic!("expected linear gradient");
    };
    assert_ne!(from, to, "clamped linear gradient must not collapse");
    editor.core.document.edit.recipe().validate().unwrap();
    // A valid radial mask whose radius handle lies beyond ±4 (center at [0.5, 3],
    // vertical radius 2 -> handle at [0.5, 5]) keeps its radius when that handle
    // is dragged slightly instead of jumping to 1.
    let radial_idx = editor.core.document.edit.recipe().masks.len();
    editor.change_edit(None, |r| {
        r.masks.push(crate::model::masks::MaskGroup {
            components: vec![crate::model::masks::MaskComponent::new(MaskShape::Radial {
                center: [0.5, 3.0],
                radii: [0.3, 2.0],
                angle: 0.,
                feather: 0.5,
            })],
            ..Default::default()
        });
    });
    editor.select_mask(Some(radial_idx), Some(0));
    frame(&mut editor, vec![]);
    // At 6.25% on a 400x400 image in a 400x400 viewport, the photo is 25x25
    // snapped to [188..213, 188..213]; [0.5, 5.0] sits at (200.5, 313).
    // Dragging down 12.5pt (+0.5 image units) grows the radius from 2.0 to 2.5.
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(200.5, 313.0),
        Pos2::new(200.5, 325.5),
    );
    let MaskShape::Radial { radii, .. } =
        editor.core.document.edit.recipe().masks[radial_idx].components[0].shape
    else {
        panic!("expected radial gradient");
    };
    assert!(
        (radii[1] - 2.5).abs() < 0.05,
        "dragging a radial handle past ±4 must not shrink it: {radii:?}"
    );
    editor.core.document.edit.recipe().validate().unwrap();
}

/// Visual check of a photo zoomed out below Fit with a radial gradient centred
/// outside the frame, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_radial_mask_outside_zoomed_out_photo() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use eframe::egui::{self, Color32, Vec2};
    let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_size(Vec2::new(720., 480.))
        .with_pixels_per_point(2.)
        .wgpu()
        .build_ui_state(
            |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let text = fastframe_text::detect();
                    crate::app::install_fonts(ui.ctx(), &text);
                    crate::app::ui::icons::install(ui.ctx());
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    let image = Arc::new(CameraImage {
                        recovered: Default::default(),
                        width: 600,
                        height: 400,
                        pixels: vec![[0.25; 3]; 240_000].into(),
                        metadata: Metadata {
                            width: 600,
                            height: 400,
                            wb: [1.; 3],
                            ..Default::default()
                        },
                        fast: false,
                        scale_factor: 1.,
                        scale_clipped: 0,
                        hdr: Default::default(),
                        infrared: Default::default(),
                    });
                    e.core.document.set_image(image);
                    e.preview.texture = Some(
                        ui.ctx()
                            .load_texture(
                                "photo",
                                egui::ColorImage::filled(
                                    [300, 200],
                                    Color32::from_rgb(75, 92, 110),
                                ),
                                egui::TextureOptions::LINEAR,
                            )
                            .into(),
                    );
                    e.core.document.edit.setup_mut().masks.push(MaskGroup {
                        components: vec![MaskComponent::new(MaskShape::Radial {
                            center: [-0.2, 0.5],
                            radii: [0.55, 0.3],
                            angle: 0.,
                            feather: 0.5,
                        })],
                        ..Default::default()
                    });
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    // Zoomed out below Fit so room appears around the photo.
                    e.view.zoom.set(0.8);
                    e.view.zoom_key = (true, 0.8);
                    e
                });
                editor.viewport_ui(ui);
            },
            None,
        );
    harness.hover_at(egui::Pos2::new(360., 240.));
    harness.run_steps(4);
    let image = harness.render().expect("wgpu could not draw the shot");
    std::fs::create_dir_all(&dir).expect("the shots folder");
    image
        .save(dir.join("zoom-out-radial-mask.png"))
        .expect("the shot");
}

/// Clicking the selected mask's row again selects none, so the photo shows
/// without its pins and overlay while the Masks panel stays open (#1363).
/// Double-clicking a selected row still renames it and keeps it selected.
#[test]
fn clicking_the_selected_mask_again_selects_none() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use eframe::egui::Vec2;
    use egui_kittest::kittest::Queryable;
    let mut harness = egui_kittest::Harness::builder()
        // Tall enough for the second mask's row below the first's open brush.
        .with_size(Vec2::new(320., 1000.))
        // Each queued event is a step: a click takes 0.15 s, and the frames run
        // between single clicks keep them from counting as double-clicks.
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    for n in 1..=2 {
                        e.core.document.edit.setup_mut().masks.push(MaskGroup {
                            name: format!("Mask {n}"),
                            components: vec![MaskComponent::new(MaskShape::Brush {
                                strokes: Vec::new(),
                            })],
                            ..Default::default()
                        });
                    }
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    harness.run_steps(10);
    let selected = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        let e = h.state().as_ref().unwrap();
        (e.selected_mask(), e.selected_component().map(|(_, c)| c))
    };
    assert_eq!(
        selected(&harness),
        (Some(0), Some(0)),
        "Masking opens with the first mask selected"
    );

    harness.get_by_label("Mask 1").click();
    harness.run_steps(10);
    assert_eq!(
        selected(&harness),
        (None, None),
        "clicking again selects none"
    );

    harness.get_by_label("Mask 2").click();
    harness.run_steps(10);
    assert_eq!(
        selected(&harness),
        (Some(1), Some(0)),
        "another row selects it"
    );

    // A gradient waiting to be added to Mask 2 goes with its selection, rather
    // than becoming a new mask on the next drag.
    harness
        .state_mut()
        .as_mut()
        .unwrap()
        .create_mask(super::Kind::Linear, Some(crate::model::masks::MaskOp::Add));
    assert!(
        harness
            .state()
            .as_ref()
            .unwrap()
            .view
            .masking
            .pending
            .is_some()
    );

    harness.get_by_label("Mask 2").click();
    harness.run_steps(10);
    assert_eq!(
        selected(&harness),
        (None, None),
        "clicking it again selects none"
    );
    assert_eq!(harness.state().as_ref().unwrap().view.masking.pending, None);

    harness.get_by_label("Mask 1").click();
    harness.run_steps(10);
    // A double-click: the second click within egui's 0.3 s of the first.
    harness.get_by_label("Mask 1").click();
    harness.get_by_label("Mask 1").click();
    harness.run_steps(10);
    let e = harness.state().as_ref().unwrap();
    assert_eq!(e.selected_mask(), Some(0), "a double-click keeps it");
    assert_eq!(
        e.view.masking.renaming.as_ref().map(|r| r.mask),
        e.core.document.edit.recipe().masks[0].id
    );
}

/// A gradient chosen from a mask's Subtract menu and still waiting to be
/// drawn is dropped once Undo takes that mask away (its own creation
/// undone): the drag adds nothing, and makes no new mask of it.
#[test]
fn a_waiting_gradient_with_an_operation_does_not_outlive_undo() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.2; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                if editor.view.is(crate::app::develop::state::Tool::Mask) {
                    editor.mask_keys(ui.ctx())
                }
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let drag = |editor: &mut Editor, a: Pos2, b: Pos2| {
        frame(editor, vec![egui::Event::PointerMoved(a), button(a, true)]);
        for k in 1..=8 {
            frame(
                editor,
                vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 8.)],
            );
        }
        frame(editor, vec![button(b, false)]);
    };
    let mask = |name: &str| MaskGroup {
        name: name.into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    };
    let subtract_linear = |editor: &mut Editor| {
        in_edit_frame(&ctx, editor, |e| {
            e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
        })
    };
    editor.change_edit(None, |r| {
        r.masks = vec![mask("A"), mask("B"), mask("C")];
    });
    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    frame(&mut editor, vec![]);

    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(restored, [mask("A"), mask("B"), mask("C")]);

    // Make a mask, Subtract a gradient from it, then undo its making.
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Brush, None));
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 4);
    assert_eq!(editor.selected_mask(), Some(3));
    subtract_linear(&mut editor);
    editor.undo();
    assert_eq!(editor.core.document.edit.recipe().masks, restored);
    drag(&mut editor, Pos2::new(100., 40.), Pos2::new(100., 160.));
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        restored,
        "no new mask is made of it"
    );
    assert_eq!(editor.selected_mask(), None);
}

/// An editor in Masking on a 400×400 photo shown at 200×200, with `masks`.
fn masking_on_photo(ctx: &egui::Context, masks: Vec<crate::model::masks::MaskGroup>) -> Editor {
    let metadata = Metadata {
        width: 400,
        height: 400,
        wb: [1.; 3],
        ..Default::default()
    };
    masking_on(ctx, vec![[0.2; 3]; 160000], metadata, masks)
}
/// [`masking_on_photo`] of a 400 × 400 photo of `pixels`.
fn masking_on(
    ctx: &egui::Context,
    pixels: Vec<[f32; 3]>,
    metadata: Metadata,
    masks: Vec<crate::model::masks::MaskGroup>,
) -> Editor {
    let mut editor = Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    editor.change_edit(None, |r| r.masks = masks);
    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    photo_frame(&mut editor, vec![]);
    editor
}
/// One frame of the photo in Masking, with its keys.
fn photo_frame(editor: &mut Editor, events: Vec<egui::Event>) {
    photo_frame_with(editor, events, egui::Modifiers::NONE)
}
/// [`photo_frame`] with `modifiers` held.
fn photo_frame_with(editor: &mut Editor, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
    let ctx = editor.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
            events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                .chain(events)
                .collect(),
            ..Default::default()
        },
        |ui| {
            if editor.view.is(crate::app::develop::state::Tool::Mask) {
                editor.mask_keys(ui.ctx())
            }
            editor.viewport_ui(ui);
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
}
fn primary(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}
/// A drag from `a` 40 points down, already pressed.
fn drag_on_from(editor: &mut Editor, a: Pos2) {
    for k in 1..=4 {
        photo_frame(
            editor,
            vec![egui::Event::PointerMoved(a + Vec2::new(0., 10. * k as f32))],
        );
    }
    photo_frame(editor, vec![primary(a + Vec2::new(0., 40.), false)]);
}
fn brush_mask(name: &str) -> crate::model::masks::MaskGroup {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    MaskGroup {
        name: name.into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    }
}
fn delete_key() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The press that starts a gradient waiting for a new mask's Subtract,
/// followed by the Undo that takes that mask away and the pointer's first
/// move in one frame: the drag that starts in the frame the gradient is
/// dropped moves nothing, not A's pin.
///
/// A handle shows only on the selected mask, and a gradient waiting with an
/// operation waits on the selected mask, so once Undo takes that mask away
/// (dropping the gradient) no mask's handles show under the press: only a
/// pin can be reached.
#[test]
fn no_drag_starts_in_the_frame_a_waiting_gradient_is_dropped() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    // A is a gradient: its pin at the photo's centre.
    let a = gradient_a();
    let pin = Pos2::new(100., 100.);
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![a.clone(), brush_mask("B"), brush_mask("C")]);
    // Control: with A selected, a drag from there moves A.
    editor.select_mask(Some(0), Some(0));
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    drag_on_from(&mut editor, pin);
    assert_ne!(editor.core.document.edit.recipe().masks[0], a, "control");
    editor.undo();
    assert_eq!(editor.core.document.edit.recipe().masks[0], a);

    // A new mask, then Subtract ▸ Linear on it.
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Brush, None));
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 4);
    in_edit_frame(&ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    // The button goes down to draw the gradient; Undo comes before the
    // pointer's first move.
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    editor.undo();
    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(restored, [a, brush_mask("B"), brush_mask("C")]);
    assert_eq!(editor.selected_mask(), None, "deselected");
    // Select A while the spent press is still held so A's pin is live; the
    // held press must still drag nothing.
    editor.select_mask(Some(0), Some(0));
    drag_on_from(&mut editor, pin);
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        restored,
        "A is left as it was"
    );
}

/// One frame of Develop's shortcuts, then the photo in Masking, as the
/// workspace runs them: a key there (Undo) is handled before the photo.
fn shortcut_frame(editor: &mut Editor, events: Vec<egui::Event>) {
    let ctx = editor.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
            events,
            ..Default::default()
        },
        |ui| {
            editor.view.masking.leave();
            editor.develop_shortcuts(ui.ctx());
            editor.viewport_ui(ui);
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
}

/// The press that starts a gradient waiting for a new mask's Subtract, held
/// through the Cmd+Z that takes that mask away, in a frame of its own, then
/// moved in a later one: the press was made to draw the dropped gradient, so
/// the drag it starts moves no pin of A's, however many frames later it
/// starts.
#[test]
fn a_press_held_through_the_undo_that_drops_its_gradient_drags_nothing() {
    let a = gradient_a();
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    assert_eq!(editor.core.document.edit.recipe().masks[0], a);
    // Pressed on A's pin, held.
    let pin = Pos2::new(100., 100.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    let cmd = egui::Modifiers {
        command: true,
        mac_cmd: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..Default::default()
    };
    shortcut_frame(
        &mut editor,
        vec![
            egui::Event::ModifiersChanged(cmd),
            egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: true,
                repeat: false,
                modifiers: cmd,
            },
            egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: false,
                repeat: false,
                modifiers: cmd,
            },
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ],
    );
    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(
        restored,
        [a.clone(), brush_mask("B"), brush_mask("C")],
        "undone"
    );
    let steps = editor.core.document.edit.history().steps().0.len();
    drag_on_from(&mut editor, pin);
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        restored,
        "A is left as it was"
    );
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
    // The next press is the user's own: with A selected, a drag from the pin moves A.
    editor.select_mask(Some(0), Some(0));
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    drag_on_from(&mut editor, pin);
    assert_ne!(
        editor.core.document.edit.recipe().masks[0],
        a,
        "a new press drags"
    );
}

fn gradient_a() -> crate::model::masks::MaskGroup {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    MaskGroup {
        name: "A".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.3, 0.5],
            to: [0.7, 0.5],
        })],
        ..Default::default()
    }
}
fn button(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}
/// Cmd+Z, or Ctrl+Z, pressed and let go.
fn undo_keys() -> Vec<egui::Event> {
    let cmd = egui::Modifiers {
        command: true,
        mac_cmd: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..Default::default()
    };
    let z = |pressed| egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed,
        repeat: false,
        modifiers: cmd,
    };
    vec![
        egui::Event::ModifiersChanged(cmd),
        z(true),
        z(false),
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ]
}
fn escape_key() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}
/// Masks A (a gradient), B and C, then a brush mask made after them as a
/// step of its own, selected, with a Subtract gradient waiting on it: Undo
/// takes the new mask away, and the gradient with it.
fn subtract_waiting_on_a_new_mask(ctx: &egui::Context) -> Editor {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    let mut editor = masking_on_photo(ctx, vec![gradient_a(), brush_mask("B"), brush_mask("C")]);
    in_edit_frame(ctx, &mut editor, |e| e.create_mask(Kind::Brush, None));
    assert_eq!(editor.selected_mask(), Some(3), "the new mask");
    in_edit_frame(ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    editor
}
/// Where A's pin is.
const PIN: Pos2 = Pos2::new(100., 100.);

/// The press held through the Undo that drops its gradient is spent
/// whichever button made it.
#[test]
fn a_secondary_press_held_through_the_undo_drags_nothing() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let right = egui::PointerButton::Secondary;
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), button(PIN, right, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(restored, [gradient_a(), brush_mask("B"), brush_mask("C")]);
    for k in 1..=4 {
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(
                PIN + Vec2::new(0., 10. * k as f32),
            )],
        );
    }
    photo_frame(
        &mut editor,
        vec![button(PIN + Vec2::new(0., 40.), right, false)],
    );
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        restored,
        "A is left as it was"
    );
}

/// Delete drops a gradient waiting for the deleted mask's Subtract; the
/// press made to draw it, held, drags no pin of what is left.
#[test]
fn a_press_held_through_the_delete_that_drops_its_gradient_drags_nothing() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![gradient_a(), brush_mask("B"), brush_mask("C")]);
    editor.select_mask(Some(1), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    photo_frame(&mut editor, vec![delete_key()]);
    assert_eq!(
        editor.core.document.edit.recipe().masks.len(),
        2,
        "B deleted"
    );
    drag_on_from(&mut editor, PIN);
    assert_eq!(
        editor.core.document.edit.recipe().masks[0],
        gradient_a(),
        "A is left as it was"
    );
}

/// Sync Scope open over Masking holds the tool's keys, as a menu does:
/// Delete there deletes no mask.
#[test]
fn delete_with_sync_scope_open_deletes_no_mask() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("B"), brush_mask("C")]);
    editor.select_mask(Some(0), Some(0));
    editor.sync_scope.open = true;
    photo_frame(&mut editor, vec![delete_key()]);
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 2);
    editor.sync_scope.open = false;
    photo_frame(&mut editor, vec![delete_key()]);
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 1);
}

/// Escape drops a waiting gradient and keeps the mask selected; the press
/// made to draw it, let go without moving, is no click on the photo: it
/// paints no dab on the selected brush.
#[test]
fn the_release_of_a_press_held_through_escape_paints_nothing() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("B"), brush_mask("C")]);
    editor.select_mask(Some(0), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    let at = Pos2::new(50., 50.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    photo_frame(&mut editor, vec![escape_key()]);
    assert!(
        editor.view.is(crate::app::develop::state::Tool::Mask),
        "still masking"
    );
    assert_eq!(editor.selected_mask(), Some(0), "B still selected");
    photo_frame(&mut editor, vec![primary(at, false)]);
    assert_eq!(
        editor.core.document.edit.recipe().masks[0],
        brush_mask("B"),
        "B is left as it was"
    );
}

/// The release of a press held through the Undo that drops its gradient,
/// without moving, zooms nothing: the photo keeps the pointer for it.
#[test]
fn the_release_of_a_press_held_through_the_undo_does_not_zoom() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(away), primary(away, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(
        restored,
        [gradient_a(), brush_mask("B"), brush_mask("C")],
        "undone"
    );
    photo_frame(&mut editor, vec![primary(away, false)]);
    photo_frame(&mut editor, vec![]);
    assert!(!editor.view.zoom.on, "not zoomed");
    assert_eq!(editor.core.document.edit.recipe().masks, restored);
}

/// A spent press ends when it is let go, even when the next press comes in
/// the same frame.
#[test]
fn the_press_after_a_spent_one_drags_even_in_the_same_frame() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(
        editor.core.document.edit.recipe().masks[0],
        gradient_a(),
        "undone"
    );
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![primary(PIN, false), primary(PIN, true)]);
    drag_on_from(&mut editor, PIN);
    assert_ne!(
        editor.core.document.edit.recipe().masks[0],
        gradient_a(),
        "the new press drags A"
    );
}

/// A spent press let go while the photo isn't in Masking (Masking closed
/// with it held) is over all the same: the first press once Masking is
/// open again drags.
#[test]
fn the_press_after_a_spent_one_let_go_outside_masking_drags() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(
        editor.core.document.edit.recipe().masks[0],
        gradient_a(),
        "undone"
    );
    // Escape closes Masking, nothing waiting any more, the button held.
    photo_frame(&mut editor, vec![escape_key()]);
    assert!(editor.view.is(Tool::None), "Masking closed");
    // Moved away before the release, so it is no click (which would zoom).
    let away = PIN + Vec2::new(0., 30.);
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(away)]);
    photo_frame(&mut editor, vec![primary(away, false)]);
    assert!(!editor.view.zoom.on);
    editor.view.set_tool(Tool::Mask);
    editor.select_mask(Some(0), Some(0));
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    drag_on_from(&mut editor, PIN);
    assert!(!editor.view.zoom.on, "not zoomed");
    assert_ne!(
        editor.core.document.edit.recipe().masks[0],
        gradient_a(),
        "the new press drags A"
    );
}

/// A gradient chosen from B's Subtract menu waits on B wherever an Undo
/// moves it: A deleted, Subtract ▸ Linear on B, then Undo puts A back before
/// B, and the drag subtracts the gradient from B, leaving A as it was.
#[test]
fn a_waiting_gradient_goes_to_its_mask_wherever_undo_moved_it() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![gradient_a(), brush_mask("B"), brush_mask("C")]);
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![delete_key()]);
    editor.select_mask(Some(0), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        [gradient_a(), brush_mask("B"), brush_mask("C")],
        "undone"
    );
    assert_eq!(editor.selected_mask(), Some(1), "B stays selected");
    let at = Pos2::new(40., 150.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    let masks = &editor.core.document.edit.recipe().masks;
    assert_eq!(masks[0], gradient_a(), "A is left as it was");
    let ops: Vec<_> = masks[1].components.iter().map(|c| c.op).collect();
    assert_eq!(ops, [MaskOp::Add, MaskOp::Subtract], "subtracted from B");
}

/// Shift+W pressed and let go.
fn shift_w() -> Vec<egui::Event> {
    let w = |pressed| egui::Event::Key {
        key: egui::Key::W,
        physical_key: Some(egui::Key::W),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    vec![
        egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
        w(true),
        w(false),
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ]
}

/// Once Escape or Shift+W closes Masking, the release of a spent press, let
/// go where it was pressed, zooms nothing.
#[test]
fn the_release_of_a_spent_press_once_masking_is_closed_does_not_zoom() {
    use crate::app::develop::state::Tool;
    for (closer, keys) in [("Escape", vec![escape_key()]), ("Shift+W", shift_w())] {
        let ctx = egui::Context::default();
        let mut editor = subtract_waiting_on_a_new_mask(&ctx);
        let away = Pos2::new(40., 160.);
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(away), primary(away, true)],
        );
        shortcut_frame(&mut editor, undo_keys());
        shortcut_frame(&mut editor, keys);
        assert!(editor.view.is(Tool::None), "{closer} closes Masking");
        photo_frame(&mut editor, vec![primary(away, false)]);
        photo_frame(&mut editor, vec![]);
        assert!(!editor.view.zoom.on, "{closer}: not zoomed");
    }
}

/// A press that begins in the very frame of the Delete or Escape that drops
/// the gradient waiting for the selected mask's Subtract was made to draw
/// it: its drag moves no pin.
#[test]
fn a_press_in_the_frame_of_the_key_that_drops_its_gradient_drags_nothing() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    for (what, key) in [("Delete", delete_key()), ("Escape", escape_key())] {
        let ctx = egui::Context::default();
        let mut editor =
            masking_on_photo(&ctx, vec![gradient_a(), brush_mask("B"), brush_mask("C")]);
        editor.select_mask(Some(1), Some(0));
        in_edit_frame(&ctx, &mut editor, |e| {
            e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
        });
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(PIN), primary(PIN, true), key],
        );
        assert!(!editor.view.masking.is_placing(), "{what} drops it");
        drag_on_from(&mut editor, PIN);
        assert_eq!(
            editor.core.document.edit.recipe().masks[0],
            gradient_a(),
            "{what}: A is left as it was"
        );
        // The next press is the user's own.
        editor.select_mask(Some(0), Some(0));
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
        );
        drag_on_from(&mut editor, PIN);
        assert_ne!(
            editor.core.document.edit.recipe().masks[0],
            gradient_a(),
            "{what}: a new press drags A"
        );
    }
}

/// An Entire Image part has nothing on the photo to edit, so a click zooms
/// while it is selected and changes nothing.
#[test]
fn a_click_zooms_with_an_entire_image_part_selected() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(
        &ctx,
        vec![MaskGroup {
            components: vec![MaskComponent::new(MaskShape::EntireImage)],
            ..Default::default()
        }],
    );
    editor.select_mask(Some(0), Some(0));
    let before = editor.core.document.edit.recipe().masks.clone();
    let at = Pos2::new(40., 160.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    photo_frame(&mut editor, vec![primary(at, false)]);
    assert!(editor.view.zoom.on, "the click zooms");
    assert_eq!(editor.core.document.edit.recipe().masks, before);
    assert!(editor.selected_component().is_some(), "still selected");
}

/// The release of a spent press is no click: a click on the same spot right
/// after it is a first click, and zooms.
#[test]
fn a_click_right_after_a_spent_release_zooms() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(away), primary(away, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    photo_frame(&mut editor, vec![primary(away, false)]);
    assert!(!editor.view.zoom.on, "the spent release zooms nothing");
    photo_frame(&mut editor, vec![primary(away, true)]);
    photo_frame(&mut editor, vec![primary(away, false)]);
    assert!(editor.view.zoom.on, "the click zooms");
}

/// A second button pressed while a spent press is held is part of it: the
/// drag that follows moves no pin.
#[test]
fn a_second_button_pressed_during_a_spent_press_drags_nothing() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let right = egui::PointerButton::Secondary;
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    shortcut_frame(&mut editor, undo_keys());
    let restored = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(restored[0], gradient_a(), "undone");
    photo_frame(&mut editor, vec![button(PIN, right, true)]);
    drag_on_from(&mut editor, PIN);
    photo_frame(
        &mut editor,
        vec![button(PIN + Vec2::new(0., 40.), right, false)],
    );
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        restored,
        "A is left as it was"
    );
}

/// Shift+W closes Masking as Done does: the gradient waiting to be drawn
/// goes, so once Masking is open again a drag on the photo draws none.
#[test]
fn shift_w_drops_the_gradient_waiting_to_be_drawn() {
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A")]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
    shortcut_frame(&mut editor, shift_w());
    assert!(editor.view.is(Tool::None), "closed");
    shortcut_frame(&mut editor, shift_w());
    assert!(editor.view.is(Tool::Mask), "open again");
    let at = Pos2::new(100., 40.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    assert_eq!(editor.core.document.edit.recipe().masks, [brush_mask("A")]);
}

/// A key that leaves Masking (White Balance's W, Before/After's Y) while
/// the press made to draw the waiting gradient is held: its release on the
/// photo zooms nothing and picks no white balance.
#[test]
fn the_release_of_a_press_held_through_a_key_that_leaves_masking_does_nothing() {
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::mask_tool::Kind;
    for key in [egui::Key::W, egui::Key::Y] {
        let ctx = egui::Context::default();
        let mut editor = masking_on_photo(&ctx, vec![brush_mask("A")]);
        in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
        let before = editor.core.document.edit.recipe().clone();
        // On the photo in both views: Y puts Before beside it.
        let away = Pos2::new(40., 100.);
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(away), primary(away, true)],
        );
        let k = |pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        shortcut_frame(&mut editor, vec![k(true), k(false)]);
        assert!(!editor.view.is(Tool::Mask), "{key:?} leaves Masking");
        photo_frame(&mut editor, vec![primary(away, false)]);
        photo_frame(&mut editor, vec![]);
        assert!(!editor.view.zoom.on, "{key:?}: not zoomed");
        assert_eq!(
            *editor.core.document.edit.recipe(),
            before,
            "{key:?}: no edit"
        );
    }
}

/// A gradient being drawn when another gradient or a brush is chosen is
/// drawn no further: nothing is made on release from its start.
#[test]
fn a_gradient_replaced_while_drawn_is_not_made_on_release() {
    use crate::app::develop::tools::mask_tool::Kind;
    for next in [Kind::Radial, Kind::Brush] {
        let ctx = egui::Context::default();
        let mut editor = masking_on_photo(&ctx, vec![brush_mask("A")]);
        in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
        let at = Pos2::new(100., 40.);
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        for k in 1..=2 {
            photo_frame(
                &mut editor,
                vec![egui::Event::PointerMoved(
                    at + Vec2::new(0., 10. * k as f32),
                )],
            );
        }
        in_edit_frame(&ctx, &mut editor, |e| e.create_mask(next, None));
        let masks = editor.core.document.edit.recipe().masks.clone();
        let end = at + Vec2::new(0., 40.);
        photo_frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
        photo_frame(&mut editor, vec![primary(end, false)]);
        assert_eq!(editor.core.document.edit.recipe().masks, masks, "{next:?}");
    }
}

/// Another tool's key leaves Masking as Done does: the gradient waiting
/// for the selected mask's Subtract goes with it.
#[test]
fn another_tools_key_drops_a_waiting_gradient() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    assert!(editor.view.masking.is_placing());
    let w = |pressed| egui::Event::Key {
        key: egui::Key::W,
        physical_key: Some(egui::Key::W),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    shortcut_frame(&mut editor, vec![w(true), w(false)]);
    assert!(editor.view.is(Tool::WhiteBalance), "White Balance open");
    assert!(!editor.view.masking.is_placing(), "the gradient is dropped");
}

/// A gradient being drawn for the selected mask's Subtract when Delete
/// takes that mask, and so the gradient, is drawn no further: a gradient
/// chosen again before the button is let go is not made from the first
/// one's start. (An Undo ends the drag itself.)
#[test]
fn a_gradient_dropped_while_drawn_is_not_made_on_release() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::MaskOp;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![gradient_a(), brush_mask("B"), brush_mask("C")]);
    editor.select_mask(Some(1), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    let at = Pos2::new(40., 60.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    for k in 1..=2 {
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(
                at + Vec2::new(0., 10. * k as f32),
            )],
        );
    }
    photo_frame(&mut editor, vec![delete_key()]);
    assert!(!editor.view.masking.is_placing(), "Delete drops it");
    let left = editor.core.document.edit.recipe().masks.clone();
    assert_eq!(left, [gradient_a(), brush_mask("C")]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
    let end = at + Vec2::new(0., 40.);
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
    photo_frame(&mut editor, vec![primary(end, false)]);
    assert_eq!(editor.core.document.edit.recipe().masks, left);
}

/// One frame of the photo in Masking at `time` seconds.
fn photo_frame_at(editor: &mut Editor, time: f64, events: Vec<egui::Event>) {
    let ctx = editor.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| {
            if editor.view.is(crate::app::develop::state::Tool::Mask) {
                editor.mask_keys(ui.ctx())
            }
            editor.viewport_ui(ui);
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
}

/// A press at `at` and `time`, held through the Undo that drops the
/// gradient it was made to draw, let go without moving 0.1 s later: egui
/// counts that release as a click.
fn spent_click_at(editor: &mut Editor, at: Pos2, time: f64) {
    photo_frame_at(
        editor,
        time,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    editor.undo();
    photo_frame_at(editor, time + 0.05, vec![]);
    photo_frame_at(editor, time + 0.1, vec![primary(at, false)]);
    assert!(!editor.view.zoom.on, "the spent release zooms nothing");
}

fn click_at(editor: &mut Editor, at: Pos2, time: f64) {
    photo_frame_at(editor, time, vec![primary(at, true)]);
    photo_frame_at(editor, time + 0.05, vec![primary(at, false)]);
}

/// A click elsewhere, a spent release, then a click where it was let go,
/// all within egui's triple-click time: the last is a first click, which
/// zooms.
#[test]
fn a_click_after_another_and_a_spent_release_zooms() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    // On the photo far from it, while the gradient waits: it does nothing.
    let elsewhere = Pos2::new(160., 40.);
    photo_frame_at(&mut editor, 10., vec![egui::Event::PointerMoved(elsewhere)]);
    click_at(&mut editor, elsewhere, 10.);
    assert!(!editor.view.zoom.on);
    spent_click_at(&mut editor, away, 10.1);
    click_at(&mut editor, away, 10.3);
    assert!(editor.view.zoom.on, "the click zooms");
}

/// A spent press of two buttons, both let go without moving, is no click:
/// a click on the same spot right after it zooms.
#[test]
fn a_click_after_a_spent_two_button_release_zooms() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    let middle = egui::PointerButton::Middle;
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(away), primary(away, true)],
    );
    editor.undo();
    photo_frame(&mut editor, vec![]);
    photo_frame(&mut editor, vec![button(away, middle, true)]);
    photo_frame(&mut editor, vec![button(away, middle, false)]);
    photo_frame(&mut editor, vec![primary(away, false)]);
    assert!(!editor.view.zoom.on, "the spent release zooms nothing");
    photo_frame(&mut editor, vec![primary(away, true)]);
    photo_frame(&mut editor, vec![primary(away, false)]);
    assert!(editor.view.zoom.on, "the click zooms");
}

/// After a spent release, a click zooms in; another past the double-click
/// time, though within egui's triple-click time of the spent release,
/// zooms out again.
#[test]
fn clicks_after_a_spent_release_past_the_double_click_time_each_zoom() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    spent_click_at(&mut editor, away, 10.);
    click_at(&mut editor, away, 10.2);
    assert!(editor.view.zoom.on, "the first click zooms in");
    click_at(&mut editor, away, 10.55);
    assert!(!editor.view.zoom.on, "the second zooms out");
}

/// A click is where it was let go, as egui counts it, though the pointer
/// moved on in the same frame: after a spent release, a click there and
/// another on the same spot are a double-click, which zooms in once.
#[test]
fn a_click_is_where_it_was_let_go() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    spent_click_at(&mut editor, away, 10.);
    photo_frame_at(&mut editor, 10.2, vec![primary(away, true)]);
    photo_frame_at(
        &mut editor,
        10.25,
        vec![
            primary(away, false),
            egui::Event::PointerMoved(Pos2::new(160., 40.)),
        ],
    );
    assert!(editor.view.zoom.on, "the first click zooms in");
    photo_frame_at(&mut editor, 10.3, vec![egui::Event::PointerMoved(away)]);
    click_at(&mut editor, away, 10.35);
    assert!(editor.view.zoom.on, "the second is no toggle");
}

/// After a spent release, a double-click zooms in once: its second click is
/// no toggle.
#[test]
fn a_double_click_after_a_spent_release_zooms_once() {
    let ctx = egui::Context::default();
    let mut editor = subtract_waiting_on_a_new_mask(&ctx);
    let away = Pos2::new(40., 160.);
    spent_click_at(&mut editor, away, 10.);
    click_at(&mut editor, away, 10.2);
    click_at(&mut editor, away, 10.3);
    assert!(editor.view.zoom.on, "zoomed in once");
}

/// A gradient waiting to be drawn as a new mask asks nothing of the masks
/// there: it outlives an Undo, which also leaves the selected mask selected.
#[test]
fn a_waiting_gradient_without_an_operation_outlives_undo() {
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    // An edit of B's own to undo, which brings back other values for it.
    editor.change_edit(None, |r| r.masks[1].adjust.exposure = 1.);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
    editor.undo();
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.selected_mask(), Some(1), "B stays selected");
    let at = Pos2::new(100., 40.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    let masks = &editor.core.document.edit.recipe().masks;
    assert_eq!(masks.len(), 3, "the gradient is drawn as a new mask");
    assert!(matches!(
        masks[2].components[0].shape,
        crate::model::masks::MaskShape::Linear { .. }
    ));
}

/// Undoing a brush stroke, with no shape waiting, leaves its mask selected.
#[test]
fn undoing_a_stroke_keeps_its_mask_selected() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    let at = Pos2::new(100., 40.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    assert_ne!(
        editor.core.document.edit.recipe().masks[1],
        brush_mask("B"),
        "painted"
    );
    editor.undo();
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.core.document.edit.recipe().masks[1], brush_mask("B"));
    assert_eq!(editor.selected_mask(), Some(1));
    assert_eq!(editor.selected_component().map(|(_, c)| c), Some(0));
}

/// Masks A and B, B selected, and an edit of B's own that changes its
/// components or its name, as `edit` makes it: once it is taken back by
/// `back` (Cmd+Z, Redo, a History click), B is still selected.
fn b_stays_selected_through(
    b: crate::model::masks::MaskGroup,
    edit: impl FnOnce(&mut Editor),
    back: impl FnOnce(&mut Editor),
) -> Editor {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), b]);
    editor.select_mask(Some(1), Some(0));
    in_edit_frame(&ctx, &mut editor, edit);
    let edited = editor.core.document.edit.recipe().masks[1].clone();
    back(&mut editor);
    photo_frame(&mut editor, vec![]);
    assert_ne!(
        editor.core.document.edit.recipe().masks[1],
        edited,
        "taken back"
    );
    assert_eq!(editor.selected_mask(), Some(1), "B stays selected");
    editor
}
/// B with a luminance range Subtracted from its brush.
fn b_with_a_range() -> crate::model::masks::MaskGroup {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    let mut b = brush_mask("B");
    b.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        })
    });
    b
}
fn subtract_a_range(e: &mut Editor) {
    use crate::app::develop::tools::mask_tool::Kind;
    e.create_mask(Kind::Luminance, Some(crate::model::masks::MaskOp::Subtract));
}
fn undo_key_frame(e: &mut Editor) {
    shortcut_frame(e, undo_keys());
}

#[test]
fn undoing_an_added_component_keeps_its_mask_selected() {
    let e = b_stays_selected_through(brush_mask("B"), subtract_a_range, undo_key_frame);
    assert_eq!(e.core.document.edit.recipe().masks[1], brush_mask("B"));
}

#[test]
fn undoing_a_removed_component_keeps_its_mask_selected() {
    let e = b_stays_selected_through(
        b_with_a_range(),
        |e| {
            e.change_edit(None, |r| {
                r.masks[1].components.remove(1);
            });
        },
        undo_key_frame,
    );
    assert_eq!(e.core.document.edit.recipe().masks[1], b_with_a_range());
}

#[test]
fn undoing_a_rename_keeps_its_mask_selected() {
    let e = b_stays_selected_through(
        brush_mask("B"),
        |e| e.change_edit(None, |r| r.masks[1].name = "Sky".into()),
        undo_key_frame,
    );
    assert_eq!(mask_names(&e), ["A", "B"]);
}

/// A rename to the name another mask of the photo goes by is refused, with a
/// warning, so Sync can tell the masks apart; its own name, trimmed, or a
/// free one goes.
#[test]
fn a_rename_to_another_masks_name_is_refused() {
    let ctx = egui::Context::default();
    let mut e = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    e.rename_mask(1, " A ");
    assert_eq!(mask_names(&e), ["A", "B"]);
    let line = e.core.messages.line();
    assert!(line.contains("Another mask is already named “A”"), "{line}");
    e.rename_mask(1, "Sky");
    assert_eq!(mask_names(&e), ["A", "Sky"]);
}

#[test]
fn redoing_an_added_component_keeps_its_mask_selected() {
    let ctx = egui::Context::default();
    let mut e = b_stays_selected_through(brush_mask("B"), subtract_a_range, undo_key_frame);
    in_edit_frame(&ctx, &mut e, |e| e.redo());
    photo_frame(&mut e, vec![]);
    assert_eq!(e.core.document.edit.recipe().masks[1], b_with_a_range());
    assert_eq!(e.selected_mask(), Some(1), "B stays selected");
}

#[test]
fn a_history_click_back_one_step_keeps_the_mask_selected() {
    b_stays_selected_through(brush_mask("B"), subtract_a_range, |e| {
        let (steps, applied) = e.core.document.edit.history().steps();
        let at = steps[applied - 2].at();
        assert!(e.core.document.edit.jump(at));
    });
}

/// A step that renames B and adds a component to it at once, undone: B
/// stays selected, as the session knows it by its identity, not by what it
/// holds.
#[test]
fn undoing_a_rename_with_a_new_component_keeps_the_mask_selected() {
    let e = b_stays_selected_through(
        brush_mask("B"),
        |e| {
            e.change_edit(None, |r| {
                r.masks[1]
                    .components
                    .push(crate::model::masks::MaskComponent {
                        op: crate::model::masks::MaskOp::Subtract,
                        ..crate::model::masks::MaskComponent::new(
                            crate::model::masks::MaskShape::LuminanceRange {
                                low: 0.5,
                                high: 1.,
                                falloff: [0.15, 0.],
                            },
                        )
                    });
                r.masks[1].name = "Sky".into();
            });
        },
        undo_key_frame,
    );
    assert_eq!(e.core.document.edit.recipe().masks[1], brush_mask("B"));
}

/// A History click back over a rename of B and, in a later step, a
/// component added to it: B stays selected.
#[test]
fn a_history_click_back_over_a_rename_and_a_new_component_keeps_the_mask_selected() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    let start = editor.core.document.edit.history().steps().1;
    editor.change_edit(None, |r| r.masks[1].name = "Sky".into());
    in_edit_frame(&ctx, &mut editor, subtract_a_range);
    assert_eq!(editor.core.document.edit.history().steps().1, start + 2);
    let at = editor.core.document.edit.history().steps().0[start - 1].at();
    assert!(editor.core.document.edit.jump(at));
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.core.document.edit.recipe().masks[1], brush_mask("B"));
    assert_eq!(editor.selected_mask(), Some(1), "B stays selected");
}

/// Two masks just alike, made from the same button and not yet painted,
/// with `selected` selected and a slider of the first moved, then Cmd+Z.
fn equal_masks_slider_undone(selected: usize) -> Editor {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("M"), brush_mask("M")]);
    editor.select_mask(Some(selected), Some(0));
    editor.change_edit(None, |r| r.masks[0].adjust.exposure = 1.);
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(
        editor.core.document.edit.recipe().masks,
        [brush_mask("M"), brush_mask("M")],
        "undone"
    );
    editor
}

#[test]
fn undoing_a_slider_of_the_first_of_two_equal_masks_keeps_it_selected() {
    let editor = equal_masks_slider_undone(0);
    assert_eq!(editor.selected_mask(), Some(0));
}

#[test]
fn undoing_and_redoing_a_slider_of_one_equal_mask_keeps_the_other_selected() {
    let ctx = egui::Context::default();
    let mut editor = equal_masks_slider_undone(1);
    assert_eq!(editor.selected_mask(), Some(1), "undone");
    in_edit_frame(&ctx, &mut editor, |e| e.redo());
    photo_frame(&mut editor, vec![]);
    assert_eq!(
        editor.core.document.edit.recipe().masks[0].adjust.exposure,
        1.
    );
    assert_eq!(editor.selected_mask(), Some(1), "redone");
}

/// A preset brings two unnamed brush masks over two unnamed brush masks of
/// the photo's own: just like them in name and kind, but not the photo's, so
/// the place selected names none of the user's masks.
#[test]
fn a_preset_of_look_alike_masks_leaves_none_selected() {
    let ctx = egui::Context::default();
    let unnamed = |amount| crate::model::masks::MaskGroup {
        amount,
        ..brush_mask("")
    };
    let mut editor = masking_on_photo(&ctx, vec![unnamed(1.), unnamed(0.9)]);
    editor.select_mask(Some(1), Some(0));
    let mut preset = editor.core.document.edit.recipe().clone();
    preset.masks = vec![unnamed(0.3), unnamed(0.7)];
    in_edit_frame(&ctx, &mut editor, |e| {
        e.core.document.edit.replace_as_step(preset, None);
    });
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.selected_mask(), None);
}

fn mask_names(editor: &Editor) -> Vec<String> {
    let masks = &editor.core.document.edit.recipe().masks;
    masks.iter().map(|m| m.name.clone()).collect()
}

/// Masks A, B and C: A deleted, B's row clicked, then Undo puts A back
/// before B. The selection names B, so it goes with B to its new place, and a
/// drag paints on B, not on A, which Undo put where B was.
#[test]
fn after_an_undo_that_moves_the_selected_mask_a_drag_paints_on_it() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(
        &ctx,
        vec![brush_mask("A"), brush_mask("B"), brush_mask("C")],
    );
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![delete_key()]);
    assert_eq!(mask_names(&editor), ["B", "C"]);
    editor.select_mask(Some(0), Some(0));
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(mask_names(&editor), ["A", "B", "C"], "undone");
    let at = Pos2::new(100., 40.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    let masks = &editor.core.document.edit.recipe().masks;
    assert_eq!(masks[0], brush_mask("A"), "A is not painted");
    assert_ne!(masks[1], brush_mask("B"), "B is painted");
    assert_eq!(masks[2], brush_mask("C"));
    assert_eq!(editor.selected_mask(), Some(1), "B's row is selected");
}

/// A copy of A, selected as it is made, is gone once Undo takes it back: the
/// selection names no mask then, not B, which Undo put where the copy was,
/// and a drag paints nothing.
#[test]
fn after_an_undo_that_takes_the_selected_mask_away_a_drag_paints_nothing() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    in_edit_frame(&ctx, &mut editor, |e| e.duplicate_mask(0));
    assert_eq!(mask_names(&editor), ["A", "A copy", "B"]);
    assert_eq!(editor.selected_mask(), Some(1), "the copy");
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(mask_names(&editor), ["A", "B"], "undone");
    let at = Pos2::new(100., 40.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    let masks = &editor.core.document.edit.recipe().masks;
    assert_eq!(
        masks[..],
        [brush_mask("A"), brush_mask("B")],
        "nothing painted"
    );
    assert_eq!(editor.selected_mask(), None);
}

/// Settings set as a whole (a preset, a paste, a snapshot) bring masks of
/// their own, as many as there were: the selected place names one of them,
/// not the mask selected, so nothing stays selected.
#[test]
fn settings_that_bring_other_masks_leave_none_selected() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    let mut preset = editor.core.document.edit.recipe().clone();
    preset.masks = vec![gradient_a(), gradient_a()];
    preset.masks[1].name = "D".into();
    in_edit_frame(&ctx, &mut editor, |e| {
        e.core.document.edit.replace_as_step(preset, None);
    });
    photo_frame(&mut editor, vec![]);
    assert_eq!(mask_names(&editor), ["A", "D"]);
    assert_eq!(editor.selected_mask(), None);
}

/// Undoing a slider of another mask keeps the list as it was: the selected
/// mask stays selected.
#[test]
fn undoing_another_masks_slider_keeps_the_selection() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    editor.change_edit(None, |r| r.masks[0].adjust.exposure = 1.);
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(editor.core.document.edit.recipe().masks[0], brush_mask("A"));
    assert_eq!(editor.selected_mask(), Some(1));
    assert_eq!(editor.selected_component().map(|(_, c)| c), Some(0));
}

/// A drag on the photo from `a` to `b`, pressed and released, with `modifiers`.
fn drag_box(editor: &mut Editor, a: Pos2, b: Pos2, modifiers: egui::Modifiers) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let frame = |editor: &mut Editor, events| photo_frame_with(editor, events, modifiers);
    frame(editor, vec![egui::Event::PointerMoved(a)]);
    frame(editor, vec![button(a, true)]);
    for k in 1..=4 {
        let at = a + (b - a) * (k as f32 / 4.);
        frame(editor, vec![egui::Event::PointerMoved(at)]);
    }
    frame(editor, vec![button(b, false)]);
    frame(editor, vec![]);
}
/// A 400 × 400 photo whose rows darken from top to bottom, with red and green
/// stripes of four pixels across them.
fn striped_photo() -> Vec<[f32; 3]> {
    (0..400 * 400)
        .map(|i| {
            let (x, y) = (i % 400, i / 400);
            let v = 0.6 - 0.5 * y as f32 / 400.;
            if (x / 4) % 2 == 0 {
                [v, v * 0.3, v * 0.2]
            } else {
                [v * 0.3, v, v * 0.2]
            }
        })
        .collect()
}
/// Metadata that develops [`striped_photo`] with its colors: identity matrices,
/// as [`crate::app::testing::blue_image`] has.
fn striped_metadata() -> Metadata {
    let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    Metadata {
        width: 400,
        height: 400,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: identity,
        cam_xyz: identity,
        ..Default::default()
    }
}
fn color_samples(editor: &Editor, m: usize) -> Vec<crate::model::masks::ColorSample> {
    match &editor.core.document.edit.recipe().masks[m].components[0].shape {
        crate::model::masks::MaskShape::ColorRange { samples, .. } => samples.clone(),
        other => panic!("{other:?} is not a Color Range"),
    }
}

/// A Color Range waiting for its sample takes a box dragged over the photo as
/// one area sample, as Lightroom does; a box over two colors keeps both, as
/// one History step.
#[test]
fn dragging_a_box_makes_a_color_range_from_the_area() {
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let steps = editor.core.document.edit.history().steps().0.len();
    drag_box(
        &mut editor,
        Pos2::new(60., 60.),
        Pos2::new(120., 120.),
        egui::Modifiers::NONE,
    );
    let samples = color_samples(&editor, 0);
    assert_eq!(samples.len(), 1);
    assert!(
        samples[0].is_area() && samples[0].colors().len() >= 2,
        "{samples:?}"
    );
    assert!(editor.view.masking.pending.is_none());
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps + 1
    );
    assert!(editor.core.document.edit.recipe().checked().is_ok());
}

/// With a Color Range selected, a dragged box picks again; with Shift it adds a
/// sample, up to Lightroom's five, as Shift-click does.
#[test]
fn shift_dragging_a_box_adds_an_area_sample() {
    use crate::model::masks::{ColorSample, MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let range = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::ColorRange {
            samples: vec![ColorSample::point([0.5, 0.1, 0.05])],
            amount: 0.5,
        })],
        ..Default::default()
    };
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![range]);
    editor.select_mask(Some(0), Some(0));
    let (a, b) = (Pos2::new(60., 60.), Pos2::new(120., 120.));
    drag_box(&mut editor, a, b, egui::Modifiers::SHIFT);
    let samples = color_samples(&editor, 0);
    assert_eq!(samples.len(), 2);
    assert!(!samples[0].is_area() && samples[1].is_area());
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    let samples = color_samples(&editor, 0);
    assert_eq!(samples.len(), 1);
    assert!(samples[0].is_area());
}

/// With a Luminance Range selected, a dragged box sets its range to the box's
/// tones: a box over the photo's darker rows makes a lower range.
#[test]
fn dragging_a_box_sets_a_luminance_range_from_its_tones() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let range = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        })],
        ..Default::default()
    };
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![range]);
    editor.select_mask(Some(0), Some(0));
    let range =
        |editor: &Editor| match editor.core.document.edit.recipe().masks[0].components[0].shape {
            MaskShape::LuminanceRange { low, high, .. } => (low, high),
            _ => unreachable!(),
        };
    drag_box(
        &mut editor,
        Pos2::new(40., 30.),
        Pos2::new(160., 60.),
        egui::Modifiers::NONE,
    );
    let top = range(&editor);
    drag_box(
        &mut editor,
        Pos2::new(40., 140.),
        Pos2::new(160., 170.),
        egui::Modifiers::NONE,
    );
    let bottom = range(&editor);
    assert!(top.0 < top.1 && bottom.0 < bottom.1, "{top:?} {bottom:?}");
    assert!(bottom.0 < top.0 && bottom.1 < top.1, "{top:?} {bottom:?}");
    assert!(top.1 < 1., "the box's brightest tone ends the range");
    assert!(editor.core.document.edit.recipe().checked().is_ok());
}

/// A Delete while a box is dragged for a Color Range lets the box go: released
/// with the Luminance Range that moved into the deleted mask's place selected,
/// it samples nothing into it.
#[test]
fn a_box_dragged_while_its_mask_is_deleted_samples_nothing() {
    use crate::model::masks::{ColorSample, MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let color = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::ColorRange {
            samples: vec![ColorSample::point([0.5, 0.1, 0.05])],
            amount: 0.5,
        })],
        ..Default::default()
    };
    let tones = MaskShape::LuminanceRange {
        low: 0.5,
        high: 1.,
        falloff: [0.15, 0.],
    };
    let luminance = MaskGroup {
        components: vec![MaskComponent::new(tones.clone())],
        ..Default::default()
    };
    let mut editor = masking_on(
        &ctx,
        striped_photo(),
        striped_metadata(),
        vec![color, luminance],
    );
    editor.select_mask(Some(0), Some(0));
    let (a, b) = (Pos2::new(40., 30.), Pos2::new(160., 60.));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(a)]);
    photo_frame(&mut editor, vec![primary(a, true)]);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) / 2.)],
    );
    photo_frame(&mut editor, vec![delete_key()]);
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 1);
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    photo_frame(&mut editor, vec![primary(b, false)]);
    photo_frame(&mut editor, vec![]);
    assert_eq!(
        editor.core.document.edit.recipe().masks[0].components[0].shape,
        tones
    );
}

/// A Shift-drag on a Color Range that already holds five samples keeps them all
/// and says why, rather than dropping them for the new box.
#[test]
fn shift_dragging_a_box_on_a_full_color_range_keeps_its_samples() {
    use crate::model::masks::{
        ColorSample, MAX_COLOR_SAMPLES, MaskComponent, MaskGroup, MaskShape,
    };
    let ctx = egui::Context::default();
    let full: Vec<ColorSample> = (0..MAX_COLOR_SAMPLES)
        .map(|i| ColorSample::point([0.5, 0.02 * i as f32, 0.05]))
        .collect();
    let range = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::ColorRange {
            samples: full.clone(),
            amount: 0.5,
        })],
        ..Default::default()
    };
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![range]);
    editor.select_mask(Some(0), Some(0));
    let steps = editor.core.document.edit.history().steps().0.len();
    drag_box(
        &mut editor,
        Pos2::new(60., 60.),
        Pos2::new(120., 120.),
        egui::Modifiers::SHIFT,
    );
    assert_eq!(color_samples(&editor, 0), full);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
    assert!(
        editor.core.messages.line().contains("five"),
        "{}",
        editor.core.messages.line()
    );
}

/// Switching to Linear Gradient while dragging a box for a waiting Color Range
/// ends the box drag: releasing must not overwrite a previously selected range
/// mask.
#[test]
fn switching_pending_shape_mid_box_drag_does_not_overwrite_selected_range() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::model::masks::{ColorSample, MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let initial = vec![ColorSample::point([0.5, 0.1, 0.05])];
    let range = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::ColorRange {
            samples: initial.clone(),
            amount: 0.5,
        })],
        ..Default::default()
    };
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![range]);
    editor.select_mask(Some(0), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, b) = (Pos2::new(40., 30.), Pos2::new(160., 60.));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(a)]);
    photo_frame(&mut editor, vec![primary(a, true)]);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) / 2.)],
    );
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    photo_frame(&mut editor, vec![primary(b, false)]);
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 1);
    assert_eq!(color_samples(&editor, 0), initial);
    assert_eq!(
        editor.view.masking.pending.map(|p| p.kind),
        Some(Kind::Linear)
    );
}

/// Pressing Escape while dragging a box for a waiting Color Range drops the
/// box drag at once, so no box stays drawn and releasing samples nothing.
#[test]
fn escape_mid_box_drag_for_waiting_color_range_ends_the_drag() {
    use crate::app::develop::tools::mask_tool::{Drag, Kind};
    let ctx = egui::Context::default();
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, b) = (Pos2::new(40., 30.), Pos2::new(160., 60.));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(a)]);
    photo_frame(&mut editor, vec![primary(a, true)]);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) / 2.)],
    );
    assert!(matches!(editor.view.masking.drag, Drag::Sample { .. }));
    photo_frame(&mut editor, vec![escape_key()]);
    assert!(editor.view.masking.pending.is_none());
    assert!(matches!(editor.view.masking.drag, Drag::None));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    photo_frame(&mut editor, vec![primary(b, false)]);
    photo_frame(&mut editor, vec![]);
    assert!(editor.core.document.edit.recipe().masks.is_empty());
    assert!(editor.view.masking.box_source.is_none());
}

/// Shift+Escape while dragging a box, with a message shown, dismisses the
/// message, which takes the key before the photo reads it; the drag egui
/// stopped for the Escape still samples nothing when the button is let go.
#[test]
fn an_escape_taken_before_the_photo_still_ends_a_box_drag() {
    // Let go later, or in the same frame as the Escape.
    for same_frame in [false, true] {
        escape_taken_before_the_photo(same_frame);
    }
}
fn escape_taken_before_the_photo(same_frame: bool) {
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, b) = (Pos2::new(40., 30.), Pos2::new(160., 60.));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(a)]);
    photo_frame(&mut editor, vec![primary(a, true)]);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(a + (b - a) / 2.)],
    );
    // The messages, drawn before the photo, take Shift+Escape.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
            events: [
                egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
                egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                },
            ]
            .into_iter()
            .chain(same_frame.then(|| primary(b, false)))
            .collect(),
            ..Default::default()
        },
        |ui| {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Escape));
            editor.viewport_ui(ui);
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
    if !same_frame {
        photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
        photo_frame(&mut editor, vec![primary(b, false)]);
    }
    photo_frame(&mut editor, vec![]);
    assert!(
        editor.core.document.edit.recipe().masks.is_empty(),
        "same frame: {same_frame}"
    );
    assert!(editor.view.masking.box_source.is_none());
}

/// Leaving the window briefly mid-drag on a Color Range sample box preserves
/// the active drag (neither losing it nor applying it), and returning to the
/// window lets the user finish the drag.
#[test]
fn pointer_gone_mid_box_drag_keeps_the_sample_and_does_not_apply() {
    use crate::app::develop::tools::mask_tool::{Drag, Kind};
    let ctx = egui::Context::default();
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, mid, b) = (
        Pos2::new(40., 30.),
        Pos2::new(100., 50.),
        Pos2::new(160., 80.),
    );
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(a)]);
    photo_frame(&mut editor, vec![primary(a, true)]);
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(mid)]);
    assert!(matches!(editor.view.masking.drag, Drag::Sample { .. }));

    // Pointer leaves the window for two frames while the button stays held.
    photo_frame(&mut editor, vec![egui::Event::PointerGone]);
    photo_frame(&mut editor, vec![]);
    assert!(
        matches!(editor.view.masking.drag, Drag::Sample { .. }),
        "drag survives brief PointerGone"
    );
    assert!(
        editor.core.document.edit.recipe().masks.is_empty(),
        "must not apply while pointer is outside"
    );

    // Pointer returns and finishes the drag.
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    photo_frame(&mut editor, vec![primary(b, false)]);
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.core.document.edit.recipe().masks.len(), 1);
}

/// Leaving Masking or clearing the document drops the reduced box-sampling
/// photo and renderer so they do not stay pinned in memory.
#[test]
fn leaving_masking_or_clearing_document_drops_the_box_source() {
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let mut editor = masking_on(&ctx, striped_photo(), striped_metadata(), vec![]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    drag_box(
        &mut editor,
        Pos2::new(40., 30.),
        Pos2::new(120., 90.),
        egui::Modifiers::NONE,
    );
    assert!(editor.view.masking.box_source.is_some());
    editor.close_masking();
    assert!(editor.view.masking.box_source.is_none());

    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    drag_box(
        &mut editor,
        Pos2::new(40., 30.),
        Pos2::new(120., 90.),
        egui::Modifiers::NONE,
    );
    assert!(editor.view.masking.box_source.is_some());
    editor.view.masking.clear_document();
    assert!(editor.view.masking.box_source.is_none());
}

/// When AI Denoise is active and its result is ready, dragging a box samples
/// from the denoised image (and switches back when AI Denoise is turned off).
#[test]
fn dragging_a_box_samples_the_ai_denoised_photo_when_active() {
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::camera_data::CameraImage;
    use crate::develop::AiSource;
    let ctx = egui::Context::default();
    let blue = vec![[0.1, 0.2, 0.7]; 400 * 400];
    let mut editor = masking_on(&ctx, blue, striped_metadata(), vec![]);
    let denoised = CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: vec![[0.1, 0.7, 0.2]; 400 * 400].into(),
        metadata: striped_metadata(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let source = AiSource::recover(denoised, rawmakase_cancel::Cancel::NEVER).unwrap();
    let full = editor.core.document.full().unwrap().clone();
    editor.core.document.ai.begin_test_request(&full);
    let plain = std::sync::Arc::downgrade(&full);
    editor.ai_denoise_update(crate::ai_denoise::Update {
        plain,
        state: crate::ai_denoise::State::Ready(source),
    });
    editor.core.document.edit.setup_mut().ai_denoise.enabled = true;
    editor.core.document.edit.setup_mut().ai_denoise.amount = 1.;
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, b) = (Pos2::new(60., 60.), Pos2::new(120., 120.));
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    let ai_lab = color_samples(&editor, 0)[0].colors()[0];
    assert!(
        ai_lab[1] < -0.05 && ai_lab[2] > 0.,
        "expected green from AI Denoise source, got {ai_lab:?}"
    );

    editor.core.document.edit.setup_mut().ai_denoise.enabled = false;
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    let raw_lab = color_samples(&editor, 0)[0].colors()[0];
    assert!(
        raw_lab[2] < -0.05,
        "expected blue from un-denoised photo once AI Denoise is off, got {raw_lab:?}"
    );
}

/// A drag that starts just outside a radial gradient's edge turns it about its
/// centre, through the photo's own pointer input, and leaves its size alone.
#[test]
fn dragging_just_outside_a_radial_gradient_turns_it() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let radial = MaskGroup {
        name: "R".into(),
        components: vec![MaskComponent::new(MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.25, 0.15],
            angle: 0.,
            feather: 0.5,
        })],
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![radial]);
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![]);
    // The edge is 50 × 30 points about (100, 100); this is a few points out
    // from it, below and right of the centre, away from every handle.
    let press = Pos2::new(141., 125.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(press), primary(press, true)],
    );
    drag_on_from(&mut editor, press);
    let MaskShape::Radial {
        center,
        radii,
        angle,
        ..
    } = editor.core.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!()
    };
    // From 31° to 58° about the centre.
    assert!((angle - 27.).abs() < 3., "{angle}");
    assert_eq!((center, radii), ([0.5, 0.5], [0.25, 0.15]));
    assert!(!editor.view.zoom.on, "the drag does not zoom");
}

/// The selected radial gradient's handles, with the pointer where a drag turns
/// it, and a linear gradient's lines, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_gradient_handles() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let photo = |e: &mut Editor, ctx: &egui::Context, shape: MaskShape| {
        e.core.module = crate::app::Module::Develop;
        e.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 600,
            height: 400,
            pixels: vec![[0.25; 3]; 240_000].into(),
            metadata: Metadata {
                width: 600,
                height: 400,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        e.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([300, 200], egui::Color32::from_rgb(75, 92, 110)),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        e.core.document.edit.setup_mut().masks.push(MaskGroup {
            components: vec![MaskComponent::new(shape)],
            ..Default::default()
        });
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        e.select_mask(Some(0), Some(0));
    };
    let draw = |e: &mut Editor, ctx: &egui::Context| {
        crate::app::ui::shots::panel(ctx, 704., |ui| {
            ui.set_height(464.);
            e.viewport_ui(ui);
        });
    };
    let size = Vec2::new(720., 480.);
    let radial = MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.25, 0.12],
        angle: 30.,
        feather: 0.4,
    };
    // Hovering a few points outside the ellipse's lower edge.
    for (name, pointer) in [
        ("gradient-radial-handles", None),
        ("gradient-radial-turn", Some(Pos2::new(285., 303.))),
    ] {
        let radial = radial.clone();
        crate::app::ui::shots::shot_hovering(
            name,
            size,
            pointer,
            move |e, ctx| photo(e, ctx, radial),
            draw,
        );
    }
    crate::app::ui::shots::shot_hovering(
        "gradient-linear-turn",
        size,
        Some(Pos2::new(520., 240.)),
        |e, ctx| {
            photo(
                e,
                ctx,
                MaskShape::Linear {
                    from: [0.5, 0.35],
                    to: [0.5, 0.65],
                },
            )
        },
        draw,
    );
}

/// An Undo while a gradient's handle is held ends that drag: moving on does
/// not write the drag's shape back over what the Undo restored, as it does not
/// for a stroke or a moved pin.
#[test]
fn an_undo_while_a_gradient_handle_is_held_ends_the_drag() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let radial = MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.25, 0.15],
        angle: 0.,
        feather: 0.5,
    };
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(
        &ctx,
        vec![MaskGroup {
            name: "R".into(),
            components: vec![MaskComponent::new(radial.clone())],
            ..Default::default()
        }],
    );
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![]);
    let shape = |e: &Editor| {
        e.core.document.edit.recipe().masks[0].components[0]
            .shape
            .clone()
    };
    // The right edge handle, at (150, 100), dragged out and back in: one step.
    let handle = Pos2::new(150., 100.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(handle), primary(handle, true)],
    );
    for k in 1..=4 {
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(
                handle + Vec2::new(5. * k as f32, 0.),
            )],
        );
    }
    photo_frame(
        &mut editor,
        vec![primary(handle + Vec2::new(20., 0.), false)],
    );
    let widened = shape(&editor);
    assert_ne!(widened, radial, "control: the handle sizes it");
    // Held again where the handle now is, moved, then Undo with the button
    // still down.
    let handle = Pos2::new(170., 100.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(handle), primary(handle, true)],
    );
    for k in 1..=3 {
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(
                handle + Vec2::new(5. * k as f32, 0.),
            )],
        );
    }
    assert_ne!(shape(&editor), widened, "control: the second drag moves it");
    shortcut_frame(&mut editor, undo_keys());
    let undone = shape(&editor);
    for k in 4..=6 {
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(
                handle + Vec2::new(5. * k as f32, 0.),
            )],
        );
    }
    photo_frame(
        &mut editor,
        vec![primary(handle + Vec2::new(30., 0.), false)],
    );
    assert_eq!(shape(&editor), undone, "the drag ended with the Undo");
}

/// Only the selected mask shows a pin on the canvas, so an unselected mask's
/// anchor on the selected linear gradient's line does not intercept a drag on
/// the selected gradient.
#[test]
fn unselected_masks_pin_does_not_intercept_selected_gradient() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let linear = MaskShape::Linear {
        from: [0.5, 0.25],
        to: [0.5, 0.75],
    };
    let radial = MaskShape::Radial {
        center: [0.25, 0.75],
        radii: [0.1, 0.1],
        angle: 0.,
        feather: 0.5,
    };
    let group = |name: &str, shape: &MaskShape| MaskGroup {
        name: name.into(),
        components: vec![MaskComponent::new(shape.clone())],
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![group("L", &linear), group("R", &radial)]);
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![]);
    // R's anchor at (50, 150), on L's no-effect line.
    let at = Pos2::new(50., 150.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    drag_on_from(&mut editor, at);
    let masks = &editor.core.document.edit.recipe().masks;
    assert_ne!(masks[0].components[0].shape, linear, "L moves");
    assert_eq!(masks[1].components[0].shape, radial, "R stays");
}

/// Moving a selected linear gradient mask by its center keeps the Move cursor
/// even when a fast drag jumps along the gradient's middle line.
#[test]
fn moving_a_gradient_by_its_pin_keeps_the_move_cursor() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let linear = MaskShape::Linear {
        from: [0.5, 0.25],
        to: [0.5, 0.75],
    };
    let group = MaskGroup {
        name: "L".into(),
        components: vec![MaskComponent::new(linear)],
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![group]);
    editor.select_mask(Some(0), Some(0));
    let run = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
        output.platform_output.cursor_icon
    };
    run(&mut editor, vec![]);
    let pin = Pos2::new(100., 100.);
    run(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    // Start the drag along the middle line, then jump 20 pt along it (past
    // HANDLE_REACH from the previous frame's pin, right on the middle line).
    run(
        &mut editor,
        vec![egui::Event::PointerMoved(Pos2::new(110., 100.))],
    );
    let icon = run(
        &mut editor,
        vec![egui::Event::PointerMoved(Pos2::new(130., 100.))],
    );
    assert_eq!(icon, egui::CursorIcon::Move);
}

/// Masking open on `masks` with the first mask's first part selected, drawn
/// tall enough for the whole drawer, for clicking its controls.
fn masking_harness(
    masks: Vec<crate::model::masks::MaskGroup>,
) -> egui_kittest::Harness<'static, Option<Editor>> {
    let mut masks = Some(masks);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 1600.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    harness.run_steps(4);
    harness
}

/// Paint and Erase choose between painting and erasing, and Paint goes back
/// to whichever of brushes A and B was last used, as does `/`'s switch.
#[test]
fn paint_goes_back_to_the_brush_last_painted_with() {
    use egui_kittest::kittest::Queryable;
    let mut h = masking_harness(vec![brush_mask("A")]);
    let brush = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        h.state().as_ref().unwrap().view.masking.brush
    };
    assert_eq!(brush(&h), 0, "brush A to start");
    h.get_by_label("B").click();
    h.run_steps(4);
    assert_eq!(brush(&h), 1);
    h.get_by_label("Erase").click();
    h.run_steps(4);
    assert_eq!(brush(&h), 2);
    assert!(
        h.query_by_label("B").is_none(),
        "A and B are painting brushes: Erase has its own"
    );
    h.get_by_label("Paint").click();
    h.run_steps(4);
    assert_eq!(brush(&h), 1, "back to B");

    // `/` from Erase paints with A, and Paint after Erase comes back to it.
    h.state_mut().as_mut().unwrap().view.masking.set_brush(2);
    h.state_mut().as_mut().unwrap().view.masking.set_brush(0);
    h.state_mut().as_mut().unwrap().view.masking.set_brush(2);
    h.run_steps(2);
    h.get_by_label("Paint").click();
    h.run_steps(4);
    assert_eq!(brush(&h), 0);
}

/// The selected mask's menu duplicates and deletes it, and a part's menu
/// deletes that part (or the mask when it is the last part).
#[test]
fn the_mask_menu_and_a_parts_remove_change_the_masks() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 0.5],
        })
    });
    let mut h = masking_harness(vec![face]);
    let masks = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks
            .clone()
    };
    h.get_by_label("Face mask options").click();
    h.run_steps(4);
    h.get_by_label("Duplicate").click();
    h.run_steps(4);
    let names: Vec<_> = masks(&h).iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Face", "Face copy"]);

    // The copy is selected; its first part, the brush, is removed via its menu.
    h.get_by_label("Brush options").click();
    h.run_steps(4);
    h.get_by_label("Remove Brush").click();
    h.run_steps(4);
    let copy = &masks(&h)[1];
    assert_eq!(copy.components.len(), 1);
    assert_eq!(copy.components[0].shape.kind(), "Linear Gradient");

    // Removing the mask's last part removes the mask itself.
    h.get_by_label("Linear Gradient options").click();
    h.run_steps(4);
    h.get_by_label("Delete mask").click();
    h.run_steps(4);
    assert_eq!(masks(&h).len(), 1);

    h.get_by_label("Face").click();
    h.run_steps(4);
    h.get_by_label("Face mask options").click();
    h.run_steps(4);
    h.get_by_label("Delete mask").click();
    h.run_steps(4);
    assert!(masks(&h).is_empty());
}

/// The mask's Invert lives in the mask's menu and a part's Invert lives in
/// that part's menu; each inverts only its own.
#[test]
fn mask_and_part_invert_are_apart() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut a = brush_mask("A");
    a.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 0.5],
        })
    });
    let mut h = masking_harness(vec![a]);
    let mask = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[0]
            .clone()
    };
    h.get_by_label("A mask options").click();
    h.run_steps(4);
    h.get_by_label("Invert").click();
    h.run_steps(4);
    assert!(mask(&h).invert);
    assert!(!mask(&h).components[0].invert);

    h.get_by_label("Brush options").click();
    h.run_steps(4);
    h.get_by_label("Invert").click();
    h.run_steps(4);
    assert!(mask(&h).components[0].invert);
}

/// Adding a part to an inverted mask folds the inversion into the parts above
/// it so the new part acts on the visible mask, and removing that new part
/// restores the mask-level invert.
#[test]
fn adding_a_part_to_an_inverted_mask_preserves_the_visible_invert() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    let mut m = brush_mask("Subject");
    m.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 0.5],
        })
    });
    let mut h = masking_harness(vec![m]);
    click_through(&mut h, &["Subject mask options", "Invert"]);
    assert!(masks_of(&h)[0].invert);

    // Add a Luminance Range to the inverted mask (adds immediately on click).
    click_through(&mut h, &["Add", "Luminance Range"]);
    let after_add = &masks_of(&h)[0];
    assert!(!after_add.invert);
    assert_eq!(after_add.components.len(), 3);
    assert!(after_add.components[1].invert_after);
    assert!(!after_add.components[2].invert_after);

    // Removing the added part normalizes the invert back onto the mask.
    click_through(
        &mut h,
        &["+ Luminance Range options", "Remove Luminance Range"],
    );
    let after_remove = &masks_of(&h)[0];
    assert!(after_remove.invert);
    assert_eq!(after_remove.components.len(), 2);
    assert!(!after_remove.components[1].invert_after);

    // The row invert buttons toggle mask and part inversion directly in one click.
    click_through(&mut h, &["Invert Subject"]);
    assert!(!masks_of(&h)[0].invert);
    {
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Brush").hover();
        h.run_steps(2);
    }
    click_through(&mut h, &["Invert Brush"]);
    assert!(masks_of(&h)[0].components[0].invert);
}

/// Linear Gradient has no tool settings card of its own, while parts with
/// settings (like Brush) show theirs in the tool card above the mask's
/// adjustments.
#[test]
fn linear_gradient_omits_tool_card() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;
    let linear = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.2],
            to: [0.5, 0.6],
        })],
        ..Default::default()
    };
    let h = masking_harness(vec![linear]);
    assert!(
        h.query_by_label("Linear Gradient settings").is_none(),
        "Linear Gradient has no settings card"
    );
    assert!(h.query_by_label("Amount").is_some());
    assert!(
        h.query_by_label("Create New Mask").is_some(),
        "Create New Mask menu replaces the tile grid once masks exist"
    );
    let create_rect = h.get_by_label("Create New Mask").rect();
    let overlay_rect = h.get_by_label("Show Overlay").rect();
    let sky_rect = h.get_by_label("Sky").rect();
    assert!(
        create_rect.top() > sky_rect.bottom(),
        "Create New Mask ({create_rect:?}) should sit below the mask list ({sky_rect:?})"
    );
    assert!(
        (create_rect.center().y - overlay_rect.center().y).abs() < 2.,
        "Create New Mask ({create_rect:?}) and Overlay switch ({overlay_rect:?}) should share a vertical middle"
    );
}

/// The inspector edits the selected part: selecting another part, adding
/// one, or making a mask shows that part's settings in place of the last.
#[test]
fn the_inspector_follows_the_selected_part() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::ColorRange {
            samples: vec![rawmakase_model::model::masks::ColorSample::Point([
                0.5, 0.1, 0.,
            ])],
            amount: 0.5,
        })
    });
    let mut h = masking_harness(vec![face]);
    let shows = |h: &egui_kittest::Harness<'_, Option<Editor>>, label: &str| {
        h.query_by_label(label).is_some()
    };
    assert!(shows(&h, "Brush settings"));
    assert!(shows(&h, "Size"), "the brush's settings");
    assert!(!shows(&h, "Refine"));

    h.get_by_label("− Color Range").click();
    h.run_steps(4);
    let e = h.state().as_ref().unwrap();
    assert_eq!(e.selected_component(), Some((0, 1)));
    assert!(shows(&h, "− Color Range settings"));
    assert!(shows(&h, "Refine"), "the color range's own settings");
    assert!(!shows(&h, "Size"));

    let e = h.state_mut().as_mut().unwrap();
    let ctx = e.context.clone();
    crate::app::testing::in_edit_frame(&ctx, e, |e| {
        e.create_mask(super::Kind::Luminance, Some(MaskOp::Add))
    });
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_component(),
        Some((0, 2))
    );
    assert!(shows(&h, "Range Low"), "the added part's settings");

    let e = h.state_mut().as_mut().unwrap();
    let ctx = e.context.clone();
    crate::app::testing::in_edit_frame(&ctx, e, |e| e.create_mask(super::Kind::Brush, None));
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_component(),
        Some((1, 0))
    );
    assert!(shows(&h, "Size"), "a new mask's part");
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[1]
            .name,
        "Brush",
        "a new mask is named by its kind"
    );
    assert!(shows(&h, "Amount"));
}

/// Deleting an unselected mask leaves the selected mask selected, and removing
/// an unselected component leaves the selected component selected.
#[test]
fn removing_unselected_mask_or_component_keeps_selection() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut second = brush_mask("Second");
    second.components.push(MaskComponent {
        op: MaskOp::Subtract,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 0.5],
        })
    });
    second.components.push(MaskComponent {
        op: MaskOp::Intersect,
        ..MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.4,
            high: 0.8,
            falloff: [0.1, 0.1],
        })
    });
    let mut h = masking_harness(vec![brush_mask("First"), second]);
    h.get_by_label("Second").click();
    h.run_steps(4);
    h.get_by_label("∩ Luminance Range").click();
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_component(),
        Some((1, 2))
    );

    // Delete the unselected first mask via its own options menu.
    h.get_by_label("First mask options").click();
    h.run_steps(4);
    h.get_by_label("Delete mask").click();
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_component(),
        Some((0, 2))
    );

    // Remove the unselected first component; the selected Luminance Range shifts
    // from index 2 to 1 and stays selected.
    h.get_by_label("Brush options").click();
    h.run_steps(4);
    h.get_by_label("Remove Brush").click();
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_component(),
        Some((0, 1))
    );
}

/// Masking's keys wait while a menu is open: Delete does not delete the
/// selected mask and Escape does not close Masking.
#[test]
fn mask_keys_wait_while_a_menu_is_open() {
    use egui_kittest::kittest::Queryable;
    let mut h = masking_harness(vec![brush_mask("Face")]);
    h.get_by_label("Face mask options").click();
    h.run_steps(4);
    assert!(egui::Popup::is_any_open(&h.ctx));

    let ctx = h.ctx.clone();
    let e = h.state_mut().as_mut().unwrap();
    ctx.input_mut(|i| {
        i.events.push(egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        i.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    });
    e.mask_keys(&ctx);
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(e.view.is(crate::app::develop::state::Tool::Mask));
}

/// Inverted masks and components expose ", inverted" to screen readers, and a
/// full mask list explains why Duplicate is disabled right inside the menu.
#[test]
fn inverted_labels_and_full_duplicate_note() {
    use egui_kittest::kittest::Queryable;
    let mut masks: Vec<_> = (0..crate::model::masks::MAX_GROUPS)
        .map(|i| brush_mask(&format!("Mask {}", i + 1)))
        .collect();
    masks[0].invert = true;
    masks[0].components[0].invert = true;
    let mut h = masking_harness(masks);
    assert!(h.query_by_label("Mask 1, inverted").is_some());
    assert!(h.query_by_label("Brush, inverted").is_some());

    h.get_by_label("Mask 1 mask options").click();
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("at most")
            .or_else(|| h.query_by_label_contains("masks"))
            .is_some(),
        "disabled Duplicate should show the reason inside the menu"
    );
}

/// Scrolling the adjustments area keeps the New mask bar and mask list pinned
/// at the top of the drawer, while the sliders move up beneath them.
#[test]
fn scrolling_adjustments_keeps_the_mask_list_pinned() {
    use egui_kittest::kittest::Queryable;
    let mut masks = Some(vec![brush_mask("Face"), brush_mask("Sky")]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 800.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    let create_before = h.get_by_label("Create New Mask").rect();
    let face_before = h.get_by_label("Face").rect();
    let sky_before = h.get_by_label("Sky").rect();
    let size_before = h.get_by_label("Size").rect();
    let amount_before = h.get_by_label("Amount").rect();
    assert!(
        create_before.top() > sky_before.bottom(),
        "New mask bar should sit below the mask list"
    );

    // Scroll inside the adjustments area below the pinned mask list and part card.
    h.hover_at(egui::Pos2::new(160., amount_before.center().y.min(760.)));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::Vec2::new(0., -320.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);

    let create_after = h.get_by_label("Create New Mask").rect();
    let face_after = h.get_by_label("Face").rect();
    let sky_after = h.get_by_label("Sky").rect();
    let size_after = h.get_by_label("Size").rect();
    let amount_after = h.get_by_label("Amount").rect();

    assert_eq!(
        create_after.top(),
        create_before.top(),
        "New mask bar should stay pinned while adjustments scroll"
    );
    assert_eq!(
        face_after.top(),
        face_before.top(),
        "selected mask row should stay pinned while adjustments scroll"
    );
    assert_eq!(
        sky_after.top(),
        sky_before.top(),
        "other mask rows should stay pinned while adjustments scroll"
    );
    assert_eq!(
        size_after.top(),
        size_before.top(),
        "part settings card should stay pinned while adjustments scroll"
    );
    assert!(
        amount_after.top() < amount_before.top() - 100.,
        "adjustments should scroll up beneath the pinned mask list (before={amount_before:?}, after={amount_after:?})"
    );
}

/// With many masks in a normal-height panel, the pinned mask list caps its
/// height so the selected mask's adjustments stay visible below it.
#[test]
fn many_masks_cap_the_pinned_list_height() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut masks = Some(
        (1..=12)
            .map(|i| MaskGroup {
                name: format!("Mask {i}"),
                components: vec![MaskComponent::new(MaskShape::Linear {
                    from: [0.5, 0.2],
                    to: [0.5, 0.6],
                })],
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    );
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 680.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    let amount_rect = h.get_by_label("Amount").rect();
    assert!(
        amount_rect.bottom() < 420.,
        "pinned mask list should cap its height so the Amount slider stays well inside the panel ({amount_rect:?})"
    );
}

/// While the Luminance Range graph holds keyboard focus, Delete/Backspace reset
/// the range instead of deleting the mask, and Left/Right nudge the range
/// instead of triggering Develop's photo navigation.
#[test]
fn focused_range_bar_keeps_delete_and_arrows_from_mask_and_photo_shortcuts() {
    use crate::app::shell::commands::registry::bindings as b;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let lum = MaskGroup {
        name: "Midtones".into(),
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.20,
            high: 0.70,
            falloff: [0.10, 0.10],
        })],
        ..Default::default()
    };
    let mut masks = Some(vec![lum]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 800.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                // Run the same shortcut dispatch order Develop uses before
                // drawing the Masking drawer.
                let ctx = ui.ctx().clone();
                if !crate::app::ui::range_bar::has_focus(&ctx) {
                    let _ = editor.keys(&ctx).take(&b::NEXT);
                    let _ = editor.keys(&ctx).take(&b::PREVIOUS);
                }
                editor.mask_keys(&ctx);
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    // Focus the Luminance Range graph.
    h.get_by_label_contains("Luminance Range:").focus();
    h.run_steps(2);
    assert!(
        crate::app::ui::range_bar::has_focus(&h.ctx),
        "focused RangeBar should report focus"
    );

    // ArrowRight nudges the range instead of being consumed by NEXT.
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    let range = |h: &egui_kittest::Harness<'_, Option<Editor>>| match h
        .state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks[0]
        .components[0]
        .shape
    {
        MaskShape::LuminanceRange { low, high, falloff } => (low, high, falloff),
        _ => panic!("expected LuminanceRange"),
    };
    let (low, high, _) = range(&h);
    assert!(
        (low - 0.21).abs() < 1e-4 && (high - 0.71).abs() < 1e-4,
        "ArrowRight should nudge focused RangeBar, got ({low}, {high})"
    );

    // Delete resets the range to defaults instead of deleting the mask.
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks
            .len(),
        1,
        "Delete on focused RangeBar must not delete the mask"
    );
    let (low, high, falloff) = range(&h);
    assert!(
        (low - 0.5).abs() < 1e-4 && (high - 1.0).abs() < 1e-4 && (falloff[0] - 0.15).abs() < 1e-4,
        "Delete on focused RangeBar should reset to defaults, got ({low}, {high}, {falloff:?})"
    );

    // Nudge left, then Backspace resets again without deleting the mask.
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(2);
    assert!((range(&h).0 - 0.49).abs() < 1e-4);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks
            .len(),
        1
    );
    assert!((range(&h).0 - 0.5).abs() < 1e-4);

    // Once focus leaves the RangeBar, Delete removes the selected mask again.
    h.get_by_label("Midtones").focus();
    h.run_steps(2);
    assert!(!crate::app::ui::range_bar::has_focus(&h.ctx));
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks
            .is_empty(),
        "Delete after leaving RangeBar should delete the selected mask"
    );
}

/// Double-clicking a mask row below an expanded mask still opens inline rename
/// even though the first click collapses the mask above it and shifts the row
/// upward before the second click lands, and never double-clicks an inspector
/// slider that shifted into the old row's position.
#[test]
fn double_clicking_a_mask_below_an_expanded_mask_opens_rename() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;

    let mut face = brush_mask("Face");
    for _ in 0..3 {
        face.components.push(MaskComponent {
            op: MaskOp::Subtract,
            ..MaskComponent::new(MaskShape::Linear {
                from: [0.5, 0.],
                to: [0.5, 0.5],
            })
        });
    }
    let mut sky = MaskGroup {
        name: "Bright sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.1],
            to: [0.5, 0.6],
        })],
        ..Default::default()
    };
    sky.amount = 1.5;
    sky.adjust.exposure = 1.25;
    let mut h = masking_harness(vec![face, sky]);

    // "Face" has 4 components expanded above "Bright sky"; selecting "Bright
    // sky" (1 Linear Gradient, no part card) shifts its Amount/Temp sliders up
    // into "Bright sky"'s old Y position.
    let sky_pos = h.get_by_label("Bright sky").rect().center();
    let click_at = |h: &mut egui_kittest::Harness<'_, Option<Editor>>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    };
    click_at(&mut h, sky_pos);
    // Let the collapsed layout settle within the double-click interval (0.10 s).
    h.run_steps(2);
    click_at(&mut h, sky_pos);
    h.run_steps(2);

    let e = h.state().as_ref().unwrap();
    assert_eq!(e.selected_mask(), Some(1));
    assert!(
        e.view.masking.is_renaming(),
        "second click at Bright sky's original coordinates should open rename"
    );
    let sky_after = &e.core.document.edit.recipe().masks[1];
    assert!(
        (sky_after.amount - 1.5).abs() < 1e-4 && (sky_after.adjust.exposure - 1.25).abs() < 1e-4,
        "inspector sliders that shifted under the pointer must not reset on double-click ({:?})",
        (sky_after.amount, sky_after.adjust.exposure)
    );
    assert!(
        !egui::Popup::is_any_open(&h.ctx),
        "shifted row controls under the pointer must not open a menu"
    );
}

/// Clicking the "Overlay" label next to the switch toggles the overlay.
#[test]
fn overlay_label_toggles_overlay() {
    use egui_kittest::kittest::Queryable;
    let mut h = masking_harness(vec![brush_mask("Face")]);
    assert!(h.state().as_ref().unwrap().mask_overlay_on());
    h.get_by_label("Overlay").click();
    h.run_steps(4);
    assert!(!h.state().as_ref().unwrap().mask_overlay_on());
    h.get_by_label("Overlay").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().mask_overlay_on());
}

/// Clicking the pinned part settings card's header collapses and expands its
/// controls.
#[test]
fn part_card_collapses_and_expands() {
    use egui_kittest::kittest::Queryable;
    let mut h = masking_harness(vec![brush_mask("Face")]);
    assert!(h.query_by_label("Size").is_some());
    h.get_by_label("Brush settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("Size").is_none());
    h.get_by_label("Brush settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("Size").is_some());
}

/// The selected part's settings card sits pinned below the New mask bar—above
/// the adjustment sliders—keeping the mask list compact and uniform.
#[test]
fn part_settings_card_sits_pinned_below_new_mask_bar() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;
    let lum = MaskGroup {
        name: "Bright sky".into(),
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        })],
        ..Default::default()
    };
    let vignette = MaskGroup {
        name: "Vignette".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.2],
            to: [0.5, 0.6],
        })],
        ..Default::default()
    };
    let h = masking_harness(vec![lum, vignette]);
    let part_row = h.get_by_label("Luminance Range").rect();
    let next_mask = h.get_by_label("Vignette").rect();
    let new_mask = h.get_by_label("Create New Mask").rect();
    let card_header = h.get_by_label("Luminance Range settings").rect();
    let range_low = h.get_by_label("Range Low").rect();
    let amount = h.get_by_label("Amount").rect();
    assert!(
        part_row.bottom() < next_mask.top(),
        "next mask should sit directly beneath the selected mask's rows (part_row={part_row:?}, next_mask={next_mask:?})"
    );
    assert!(
        next_mask.bottom() < new_mask.top(),
        "next mask should stay above Create New Mask (next_mask={next_mask:?}, new_mask={new_mask:?})"
    );
    assert!(
        card_header.top() > new_mask.bottom(),
        "part settings card should sit below Create New Mask (card_header={card_header:?}, new_mask={new_mask:?})"
    );
    assert!(
        range_low.top() > card_header.bottom(),
        "part settings controls should sit inside the card below its header (range_low={range_low:?}, card_header={card_header:?})"
    );
    assert!(
        amount.top() > range_low.bottom(),
        "adjustment sliders should sit below the pinned part settings card (amount={amount:?}, range_low={range_low:?})"
    );
}

/// Collapsing the pinned part settings card and switching to another part
/// auto-expands the card for the newly selected part.
#[test]
fn switching_part_reexpands_collapsed_settings_card() {
    use crate::model::masks::{MaskComponent, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.components
        .push(MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        }));
    let mut h = masking_harness(vec![face]);
    assert!(h.query_by_label("Size").is_some());
    // Clicking the Brush settings header collapses the card.
    h.get_by_label("Brush settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("Size").is_none());
    // Switching to Luminance Range auto-expands the card for it.
    h.get_by_label("+ Luminance Range").click();
    h.run_steps(4);
    assert!(h.query_by_label("Range Low").is_some());
}

/// Toggling the pinned part settings card via keyboard keeps focus on its
/// header across the collapsed/expanded transition.
#[test]
fn keyboard_toggle_preserves_focus_on_part_settings_card() {
    use crate::model::masks::{MaskComponent, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.components
        .push(MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        }));
    let mut h = masking_harness(vec![face]);
    assert!(h.query_by_label("Size").is_some());

    // Focus the Brush settings card header, collapse with Space, then re-expand
    // with Space without refocusing.
    h.get_by_label("Brush settings").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert!(
        h.query_by_label("Size").is_none(),
        "Space on focused card header should collapse Brush settings"
    );
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert!(
        h.query_by_label("Size").is_some(),
        "second Space should re-expand Brush settings because focus was preserved"
    );

    // Focus the inactive Luminance Range row and press Space to select it.
    h.get_by_label("+ Luminance Range").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert!(
        h.query_by_label("Range Low").is_some(),
        "Space on focused inactive part row should select it and show its settings card"
    );
}

/// "Reset edits" in a mask's options menu is disabled when neutral and resets
/// both adjustment sliders and Amount when edited.
#[test]
fn reset_edits_in_mask_menu_resets_adjustments_and_amount() {
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.amount = 1.6;
    face.adjust.exposure = 0.75;
    let mut h = masking_harness(vec![face]);
    h.get_by_label("Face mask options").click();
    h.run_steps(4);
    h.get_by_label("Reset edits").click();
    h.run_steps(4);
    let m = &h
        .state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks[0];
    assert_eq!(m.amount, 1.);
    assert_eq!(m.adjust, crate::model::masks::LocalAdjust::default());
}

/// Switching between masks of different part heights keeps the adjustment
/// pane's scroll offset unchanged.
#[test]
fn switching_masks_keeps_adjustment_scroll_position() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;
    let linear = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.2],
            to: [0.5, 0.6],
        })],
        ..Default::default()
    };
    let mut masks = Some(vec![brush_mask("Face"), linear]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 800.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);
    let amount_y = h.get_by_label("Amount").rect().center().y;
    h.hover_at(egui::Pos2::new(160., amount_y.min(760.)));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::Vec2::new(0., -240.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    let amount_top_brush = h.get_by_label("Amount").rect().top();
    let dehaze_top_brush = h.get_by_label("Dehaze").rect().top();
    let rel_brush = dehaze_top_brush - amount_top_brush;

    // Switch to Linear Gradient (no part settings card); the scroll offset of
    // mask-inspector stays preserved so Amount remains scrolled above the pane.
    h.get_by_label("Sky").click();
    h.run_steps(4);
    let create_bottom = h.get_by_label("Create New Mask").rect().bottom();
    let amount_top_linear = h.get_by_label("Amount").rect().top();
    let dehaze_top_linear = h.get_by_label("Dehaze").rect().top();
    assert!(
        amount_top_linear < create_bottom,
        "Amount should remain scrolled above the divider after switching masks (amount_top={amount_top_linear}, create_bottom={create_bottom})"
    );
    assert!((dehaze_top_linear - amount_top_linear - rel_brush).abs() < 1.);
}

/// In a very short drawer, the mask list unpins and scrolls together with the
/// adjustments instead of squeezing sliders into a tiny slit.
#[test]
fn short_drawer_unpins_and_scrolls_together() {
    use egui_kittest::kittest::Queryable;
    let mut masks = Some(vec![brush_mask("Face"), brush_mask("Sky")]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 360.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);
    let face_before = h.get_by_label("Face").rect();
    h.hover_at(egui::Pos2::new(160., 200.));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::Vec2::new(0., -200.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    let face_after = h.get_by_label("Face").rect();
    assert!(
        face_after.top() < face_before.top() - 80.,
        "short drawer should unpin and scroll the mask list with adjustments (before={face_before:?}, after={face_after:?})"
    );
}

/// Adjustment subsections collapse, expand, show per-group reset only when
/// edited, keep reset aligned with the header, and reset only their own group.
#[test]
fn adjustment_groups_collapse_expand_and_reset_individually() {
    use egui_kittest::kittest::Queryable;
    let mut mask = crate::model::masks::MaskGroup {
        name: "Sky".into(),
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Linear {
                from: [0.5, 0.2],
                to: [0.5, 0.6],
            },
        )],
        ..Default::default()
    };
    mask.adjust.exposure = 0.75;
    mask.adjust.temperature = 0.4;
    mask.adjust.color = [0.5, 0.3];
    let mut masks = Some(vec![mask]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 960.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    // Tone comes before Color, and Reset Tone aligns with the Tone header.
    let tone = h.get_by_label("Tone").rect();
    let reset_tone = h.get_by_label("Reset Tone").rect();
    let exposure = h.get_by_label("Exposure").rect();
    let color = h.get_by_label("Color").rect();
    assert!(
        (tone.center().y - reset_tone.center().y).abs() < 1.,
        "Reset Tone should sit on the Tone header's vertical middle ({tone:?} vs {reset_tone:?})"
    );
    assert!(exposure.top() > tone.bottom() && exposure.bottom() < color.top());
    assert!(h.query_by_label("Reset Color").is_some());
    assert!(h.query_by_label("Reset Presence").is_none());
    assert!(h.query_by_label("Reset Detail").is_none());

    // Collapsing Tone hides Exposure, pulls Color up, and keeps Reset Tone reachable.
    let color_before = color.top();
    h.get_by_label("Tone").click();
    h.run_steps(4);
    assert!(h.query_by_label("Exposure").is_none());
    assert!(h.get_by_label("Color").rect().top() < color_before - 100.);
    assert!(h.query_by_label("Reset Tone").is_some());

    // Resetting Tone clears Exposure, records its History step, hides Reset Tone,
    // leaves Color edits intact, and can be undone.
    h.get_by_label("Reset Tone").click();
    h.run_steps(4);
    assert!(h.query_by_label("Reset Tone").is_none());
    assert!(h.query_by_label("Reset Color").is_some());
    {
        let editor = h.state().as_ref().unwrap();
        let adjust = editor.core.document.edit.recipe().masks[0].adjust;
        assert_eq!(adjust.exposure, 0.);
        assert_eq!(adjust.temperature, 0.4);
        assert_eq!(adjust.color, [0.5, 0.3]);
        let (steps, at) = editor.core.document.edit.history().steps();
        assert_eq!(steps[at - 1].name, "Sky: Reset Tone");
    }
    h.state_mut().as_mut().unwrap().undo();
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[0]
            .adjust
            .exposure,
        0.75
    );

    // Expanding Tone brings Exposure back.
    h.get_by_label("Tone").click();
    h.run_steps(4);
    assert!(h.query_by_label("Exposure").is_some());
}

/// Mask adjustment subsections follow the Develop right panel's Solo Mode,
/// expose the same Solo Mode context menu without disturbing top-level Develop
/// panels, persist through the section cache, and auto-open when Slider Keys
/// targets a slider in a folded subsection.
#[test]
fn adjustment_groups_follow_solo_mode_and_slider_keys() {
    use crate::app::ui::widgets::{SectionGroup, SectionSide, collect_sections};
    use egui_kittest::kittest::Queryable;
    let mask = crate::model::masks::MaskGroup {
        name: "Sky".into(),
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Linear {
                from: [0.5, 0.2],
                to: [0.5, 0.6],
            },
        )],
        ..Default::default()
    };
    let mut masks = Some(vec![mask]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 960.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    // Right-click Color header and enable Solo Mode: Tone, Presence and Detail
    // collapse, Color stays open, and top-level Develop panels are untouched.
    let color_pos = h.get_by_label("Color").rect().center();
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(color_pos));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: color_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: color_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert!(
        h.query_by_label("Temp").is_some(),
        "right-clicking Color must not collapse it"
    );
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);

    assert!(h.query_by_label("Exposure").is_none());
    assert!(h.query_by_label("Temp").is_some());
    assert!(h.query_by_label("Texture").is_none());
    assert!(h.query_by_label("Sharpness").is_none());

    let mut collapsed = std::collections::BTreeSet::new();
    let mut expanded = std::collections::BTreeSet::new();
    let mut solo = std::collections::BTreeSet::new();
    assert!(collect_sections(
        &h.ctx,
        &mut collapsed,
        &mut expanded,
        &mut solo
    ));
    assert!(solo.contains(SectionGroup::DevelopRight.key()));
    assert_eq!(
        collapsed,
        ["Mask: Detail", "Mask: Presence", "Mask: Tone"]
            .into_iter()
            .map(String::from)
            .collect()
    );
    assert!(!collapsed.contains("Basic"));
    assert!(!collapsed.contains("Detail"));

    // Opening Presence in Solo Mode closes Color.
    h.get_by_label("Presence").click();
    h.run_steps(4);
    assert!(h.query_by_label("Texture").is_some());
    assert!(h.query_by_label("Temp").is_none());

    // Slider Keys targeting Exposure auto-opens Tone and (in Solo Mode) closes Presence.
    h.state_mut()
        .as_mut()
        .unwrap()
        .view
        .slider_keys
        .set_moving_for_test(crate::model::params::ParameterId::Exposure);
    h.run_steps(4);
    assert!(h.query_by_label("Exposure").is_some());
    assert!(h.query_by_label("Texture").is_none());
}

/// The mask drawer `width` points wide, with `masks` and the first selected.
fn drawer_at(
    width: f32,
    masks: Vec<crate::model::masks::MaskGroup>,
) -> egui_kittest::Harness<'static, Option<Editor>> {
    let mut masks = Some(masks);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(width, 900.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);
    h
}

/// What a waiting tool wants done never moves what is under it, at the
/// narrowest column and with a wider interface font (Linux's bundled Inter is
/// wider than the Mac's). Ported from #1512.
#[test]
fn a_waiting_tools_hint_moves_no_row() {
    use crate::app::develop::tools::mask_tool::Kind as K;
    use egui_kittest::kittest::Queryable;
    let narrow = crate::app::shell::workspace::ADJUSTMENTS_MIN;
    for wider in [1., 1.2] {
        let mut h = drawer_at(narrow, vec![brush_mask("Sky")]);
        let mut fonts = h.ctx.fonts(|f| f.definitions().clone());
        for font in fonts.font_data.values_mut() {
            std::sync::Arc::make_mut(font).tweak.scale *= wider;
        }
        h.ctx.set_fonts(fonts);
        h.run_steps(4);
        let top = h.get_by_label("Amount").rect().top();
        for kind in [K::Linear, K::Radial, K::Color] {
            h.state_mut().as_mut().unwrap().create_mask(kind, None);
            h.run_steps(4);
            assert_eq!(
                h.get_by_label("Amount").rect().top(),
                top,
                "{kind:?}, font {wider}"
            );
        }
    }
}

/// The short hint says the whole of it on hover. Ported from #1512.
#[test]
fn a_waiting_tools_hint_says_all_of_it_on_hover() {
    use crate::app::develop::tools::mask_tool::Kind as K;
    use egui_kittest::kittest::Queryable;
    for (kind, short, full) in [
        (
            K::Linear,
            "Drag on the photo",
            "Drag on the photo to draw the gradient",
        ),
        (
            K::Radial,
            "Drag from centre",
            "Drag on the photo from the centre outward",
        ),
        (
            K::Color,
            "Click or drag",
            "Click a color on the photo, or drag a box over an area of it",
        ),
    ] {
        let mut h = drawer_at(
            crate::app::shell::workspace::ADJUSTMENTS_MIN,
            vec![brush_mask("Sky")],
        );
        h.state_mut().as_mut().unwrap().create_mask(kind, None);
        h.run_steps(4);
        h.get_by_label(short).hover();
        h.run_steps(40);
        assert!(h.query_by_label(full).is_some(), "{kind:?}");
    }
}

/// Entire Image is made by one click, as a new mask and as a part of one, and
/// has no settings card: nothing of it is set beyond how it combines.
#[test]
fn entire_image_is_made_at_once_as_a_mask_and_as_a_part() {
    use crate::model::masks::{MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut h = masking_harness(Vec::new());
    click_through(&mut h, &["New Entire Image mask"]);
    let made = masks_of(&h);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].name, "Entire Image");
    assert_eq!(made[0].components[0].shape, MaskShape::EntireImage);
    assert!(h.query_by_label("Amount").is_some());

    let mut h = masking_harness(vec![brush_mask("Subject")]);
    click_through(&mut h, &["Intersect", "Entire Image"]);
    let part = &masks_of(&h)[0].components[1];
    assert_eq!(
        (part.op, &part.shape),
        (MaskOp::Intersect, &MaskShape::EntireImage)
    );
}

/// Clicks each of `labels` in turn, letting the drawer settle after each.
fn click_through(h: &mut egui_kittest::Harness<'static, Option<Editor>>, labels: &[&str]) {
    use egui_kittest::kittest::Queryable;
    for label in labels {
        h.get_by_label(label).click();
        h.run_steps(4);
    }
}

fn masks_of(
    h: &egui_kittest::Harness<'static, Option<Editor>>,
) -> Vec<crate::model::masks::MaskGroup> {
    h.state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks
        .clone()
}

fn undo_in(h: &mut egui_kittest::Harness<'static, Option<Editor>>) {
    assert!(h.state_mut().as_mut().unwrap().core.document.edit.undo());
    h.run_steps(4);
}

/// An open row menu stays its own mask's where an Undo moves it, and closes
/// when the Undo takes the mask away: it never becomes another mask's.
/// Ported from #1512.
#[test]
fn an_undo_leaves_an_open_row_menu_with_its_mask() {
    use egui_kittest::kittest::Queryable;
    for right_click in [false, true] {
        let open = |h: &mut egui_kittest::Harness<'static, Option<Editor>>, name: &str| {
            if right_click {
                h.get_by_label(name).click_secondary();
            } else {
                h.get_by_label(&format!("{name} mask options")).click();
            }
            h.run_steps(4);
        };
        // A comes back before B, whose menu is open.
        let mut h = masking_harness(vec![brush_mask("A"), brush_mask("B")]);
        click_through(&mut h, &["A mask options", "Delete mask"]);
        open(&mut h, "B");
        undo_in(&mut h);
        click_through(&mut h, &["Invert"]);
        let inverted: Vec<_> = masks_of(&h).iter().map(|m| m.invert).collect();
        assert_eq!(inverted, [false, true], "right click {right_click}");
        // The copy goes, and its menu with it.
        let mut h = masking_harness(vec![brush_mask("A"), brush_mask("B")]);
        click_through(&mut h, &["A mask options", "Duplicate"]);
        open(&mut h, "A copy");
        h.get_by_label("Duplicate");
        undo_in(&mut h);
        assert!(
            h.query_by_label("Duplicate").is_none(),
            "right click {right_click}"
        );
        assert!(
            !egui::Popup::is_any_open(&h.ctx),
            "right click {right_click}"
        );
    }
}

/// A part has no identity: its open menu closes when an Undo brings another
/// back, which could have taken its place. Ported from #1512.
#[test]
fn an_undo_never_hands_a_parts_menu_to_another() {
    use crate::model::masks::{MaskComponent, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut m = brush_mask("M");
    m.components.insert(
        0,
        MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 0.5],
        }),
    );
    let mut h = masking_harness(vec![m]);
    click_through(
        &mut h,
        &["Linear Gradient options", "Remove Linear Gradient"],
    );
    click_through(&mut h, &["Brush options"]);
    h.get_by_label("Delete mask");
    undo_in(&mut h);
    assert!(h.query_by_label("Delete mask").is_none());
    assert!(h.query_by_label("Remove Brush").is_none());
    // Nor did it become the gradient's that came back before it.
    assert!(!egui::Popup::is_any_open(&h.ctx));
}

/// A menu's Invert, Duplicate, Remove and Delete are named in History as the
/// edits they are. Ported from #1512.
#[test]
fn the_menus_steps_are_named_in_history() {
    use crate::model::masks::{MaskComponent, MaskShape};
    let mut sky = brush_mask("Sky");
    sky.components.push(MaskComponent::new(MaskShape::Linear {
        from: [0.5, 0.],
        to: [0.5, 0.5],
    }));
    let mut h = masking_harness(vec![sky]);
    let mut names = Vec::new();
    for clicks in [
        &["Sky mask options", "Invert"][..],
        &["Sky mask options", "Duplicate"],
        &["+ Linear Gradient options", "Remove Linear Gradient"],
        &["Sky copy mask options", "Delete mask"],
    ] {
        click_through(&mut h, clicks);
        let (steps, at) = h
            .state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .history()
            .steps();
        names.push(steps[at - 1].step().name.clone());
    }
    assert_eq!(
        names,
        [
            "Sky",
            "Brush Mask",
            "Sky copy: Remove Component",
            "Delete Mask"
        ]
    );
}

/// With no masks, or none selected, a tool starting to wait moves nothing
/// under its hint either: the notes it replaces keep their room.
#[test]
fn a_waiting_tool_moves_nothing_without_a_selected_mask() {
    use crate::app::develop::tools::mask_tool::Kind as K;
    use egui_kittest::kittest::Queryable;
    let narrow = crate::app::shell::workspace::ADJUSTMENTS_MIN;
    for (what, masks, idle_note) in [
        ("no masks", vec![], None),
        (
            "none selected",
            vec![brush_mask("Sky")],
            Some("Select a mask above to adjust it."),
        ),
    ] {
        for wider in [1., 1.2] {
            let mut h = drawer_at(narrow, masks.clone());
            let mut fonts = h.ctx.fonts(|f| f.definitions().clone());
            for font in fonts.font_data.values_mut() {
                std::sync::Arc::make_mut(font).tweak.scale *= wider;
            }
            h.ctx.set_fonts(fonts);
            h.state_mut().as_mut().unwrap().select_mask(None, None);
            h.run_steps(4);
            let top = h.get_by_label("Done").rect().top();
            if let Some(idle_note) = idle_note {
                assert!(h.query_by_label(idle_note).is_some(), "{what}");
            }
            for kind in [K::Linear, K::Radial, K::Color] {
                h.state_mut().as_mut().unwrap().create_mask(kind, None);
                h.run_steps(4);
                assert_eq!(
                    h.get_by_label("Done").rect().top(),
                    top,
                    "{what}, {kind:?}, font {wider}"
                );
            }
            // The note kept for its room isn't read out while hidden.
            if let Some(idle_note) = idle_note {
                assert!(h.query_by_label(idle_note).is_none(), "{what}");
            }
        }
    }
}

/// Toggling a tall part settings card or switching masks across the
/// pinned/unpinned height threshold keeps keyboard focus on the activated
/// control.
#[test]
fn keyboard_toggle_across_pin_threshold_preserves_focus() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let linear = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.2],
            to: [0.5, 0.6],
        })],
        ..Default::default()
    };
    let mut masks = Some(vec![brush_mask("Face"), linear]);
    // 620 pt tall: Brush expanded (needs ~694 pt) unpins, while Brush
    // collapsed (~380 pt) and Linear (~344 pt) pin.
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 620.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);
    assert!(h.query_by_label("Size").is_some());

    // Focus "Brush settings" in the unpinned layout, collapse with Space
    // (crossing into the pinned layout), then re-expand with Space without
    // refocusing.
    h.get_by_label("Brush settings").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert!(
        h.query_by_label("Size").is_none(),
        "first Space should collapse Brush settings"
    );
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert!(
        h.query_by_label("Size").is_some(),
        "second Space should re-expand Brush settings because focus survived the unpinned->pinned switch"
    );

    // Focus "Sky" (Linear, pinned) while Face (Brush, unpinned) is selected,
    // press Space to select Sky (unpinned -> pinned), then press Space again to
    // deselect Sky without refocusing.
    h.get_by_label("Sky").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().selected_mask(), Some(1));
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert_eq!(
        h.state().as_ref().unwrap().selected_mask(),
        None,
        "second Space on Sky should deselect it because focus survived the unpinned->pinned switch"
    );
}

/// A film scan of `width` × `height` with an infrared plane and dark specks of
/// `radius` samples, three by three 16 samples apart, at its middle, which
/// Infrared Dust Removal heals: a light film (0.6), the specks 0.1, a holder 12
/// samples wide around it.
fn speckled_scan(width: u32, height: u32, radius: f32) -> Arc<CameraImage> {
    use crate::camera_data::{InfraredPlane, InfraredSlot, Source};
    let speck = |x: u32, y: u32| {
        let (dx, dy) = (x as f32 - width as f32 / 2., y as f32 - height as f32 / 2.);
        let near = |d: f32| d - 16. * (d / 16.).round().clamp(-1., 1.);
        near(dx).hypot(near(dy)) <= radius
    };
    let holder = |x: u32, y: u32| x < 12 || y < 12 || x >= width - 12 || y >= height - 12;
    let samples = (0..width * height)
        .map(
            |i| match (holder(i % width, i / width), speck(i % width, i / width)) {
                (true, _) => 2000,
                (_, true) => 40000,
                _ => 60000,
            },
        )
        .collect();
    let image = CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                [if speck(i % width, i / width) {
                    0.1
                } else {
                    0.6
                }; 3]
            })
            .collect(),
        metadata: Metadata {
            width,
            height,
            source: Source::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            has_infrared: true,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: InfraredSlot::new(Arc::new(
            InfraredPlane::new(width, height, samples).unwrap(),
        )),
    };
    Arc::new(
        crate::develop::quality::with_recovered(image, rawmakase_cancel::Cancel::NEVER).unwrap(),
    )
}

/// A Luminance Range box over a speck Infrared Dust Removal healed samples the
/// healed photo, as it is shown and the mask renders it, on a scan larger than the
/// box's reduced copy and on a smaller one, and so does a click. Before a render
/// has healed the scan at this sensitivity, neither samples anything, and each says
/// why, rather than save the dust's tones; the interface never heals a scan itself.
/// Each gesture's first sample is the first on a scan of its own, so the heal it
/// starts can't have finished before.
#[test]
fn a_box_over_healed_dust_samples_the_healed_photo() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    for (width, height) in [(1600, 1200), (400, 300)] {
        for boxed in [true, false] {
            let what = if boxed { "box" } else { "click" };
            let ctx = egui::Context::default();
            let range = MaskGroup {
                components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                    low: 0.,
                    high: 0.05,
                    falloff: [0.15, 0.],
                })],
                ..Default::default()
            };
            let (mut editor, image, recipe) =
                masking_on_scan(&ctx, width, height, 50., vec![range]);
            editor.select_mask(Some(0), Some(0));
            photo_frame(&mut editor, vec![]);
            let range = |editor: &Editor| match editor.core.document.edit.recipe().masks[0]
                .components[0]
                .shape
            {
                MaskShape::LuminanceRange { low, high, .. } => (low, high),
                _ => unreachable!(),
            };
            // The specks at the photo's middle, under a box over them or a click.
            let sample = |editor: &mut Editor| match boxed {
                true => drag_box(
                    editor,
                    Pos2::new(96., 96.),
                    Pos2::new(104., 104.),
                    egui::Modifiers::NONE,
                ),
                false => click_middle(editor),
            };
            sample(&mut editor);
            assert_eq!(
                range(&editor),
                (0., 0.05),
                "{width} {what}: sampled before the heal"
            );
            assert!(
                editor.core.messages.line().contains("dust"),
                "{width} {what}: {}",
                editor.core.messages.line()
            );
            // As the render worker heals it for Develop.
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
            sample(&mut editor);
            let (low, high) = range(&editor);
            // The healed film's tone, which the dust's is far below: the range covers
            // the area as shown. A click takes a tenth either side of it.
            let healed = match boxed {
                true => low > 0.75 && high > 0.75,
                false => low > 0.7 && high > 0.9,
            };
            assert!(healed, "{width} {what}: sampled ({low}, {high})");
        }
    }
}

/// An editor in Masking on a speckled scan, Infrared Dust Removal on at
/// `sensitivity`, with `masks`; nothing healed yet. Its preview renders nothing, so
/// only what a test renders, and the heal a sample starts, heal the scan: a
/// render the edit schedules can't heal it before a sample that must wait.
fn masking_on_scan(
    ctx: &egui::Context,
    width: u32,
    height: u32,
    sensitivity: f32,
    masks: Vec<crate::model::masks::MaskGroup>,
) -> (Editor, Arc<CameraImage>, crate::model::recipe::Recipe) {
    let mut editor = masking_on(ctx, vec![[0.5; 3]; 400 * 400], striped_metadata(), vec![]);
    // Each job taken and let go of at once, unrendered.
    let (_, release) = std::sync::mpsc::channel::<()>();
    editor.core.renderer = crate::app::worker::holding(std::sync::mpsc::channel().0, release);
    let image = speckled_scan(width, height, 5.);
    editor.core.document.metadata = Some(image.metadata.clone());
    editor.core.document.set_image(image.clone());
    let mut recipe = crate::model::recipe::Recipe::for_rendered(&image.metadata);
    recipe.infrared_dust = crate::model::infrared_dust::InfraredDust::new(true, sensitivity);
    recipe.masks = masks;
    editor.change_edit(None, |r| *r = recipe.clone());
    photo_frame(&mut editor, vec![]);
    (editor, image, recipe)
}

/// A click at the photo's middle, where the specks are.
fn click_middle(editor: &mut Editor) {
    let at = Pos2::new(100., 100.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    photo_frame(editor, vec![egui::Event::PointerMoved(at)]);
    photo_frame(editor, vec![button(true)]);
    photo_frame(editor, vec![button(false)]);
    photo_frame(editor, vec![]);
}

/// A sample that finds the scan not healed at its sensitivity, though nothing will
/// render it again (Before rendered another sensitivity, which replaced the healed
/// image, and After's frame came from its cache), has it healed off the interface's
/// thread: sampled again once that is done, it takes the healed tones.
#[test]
fn a_sample_waiting_for_the_heal_has_it_made() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let range = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.,
            high: 0.05,
            falloff: [0.15, 0.],
        })],
        ..Default::default()
    };
    let (mut editor, image, after) = masking_on_scan(&ctx, 1600, 1200, 80., vec![range]);
    editor.select_mask(Some(0), Some(0));
    let mut before = after.clone();
    before.infrared_dust.sensitivity = 50.;
    for r in [&after, &before] {
        crate::develop::render_fitted(&image, r, 64, rawmakase_cancel::Cancel::NEVER).unwrap();
    }
    let range =
        |editor: &Editor| match editor.core.document.edit.recipe().masks[0].components[0].shape {
            MaskShape::LuminanceRange { low, high, .. } => (low, high),
            _ => unreachable!(),
        };
    let (a, b) = (Pos2::new(96., 96.), Pos2::new(104., 104.));
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    assert_eq!(range(&editor), (0., 0.05), "sampled before the heal");
    let started = std::time::Instant::now();
    while editor.core.document.infrared_heal.is_running() {
        assert!(started.elapsed().as_secs() < 60, "the heal never finished");
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.events(&ctx);
    }
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    let (low, high) = range(&editor);
    assert!(low > 0.75 && high > 0.75, "sampled again ({low}, {high})");
}

/// A new Color Range whose first sample waits for the scan's dust to be healed is
/// still waiting for it after, so the same box or click made again once the scan
/// is healed makes it.
#[test]
fn a_new_color_range_waits_for_the_heal_and_is_made_after() {
    use crate::app::develop::tools::mask_tool::Kind;
    let made: Vec<usize> = [true, false]
        .into_iter()
        .map(|boxed| {
            let ctx = egui::Context::default();
            let (mut editor, image, recipe) = masking_on_scan(&ctx, 1600, 1200, 50., vec![]);
            in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
            let sample = |editor: &mut Editor| match boxed {
                true => drag_box(
                    editor,
                    Pos2::new(96., 96.),
                    Pos2::new(104., 104.),
                    egui::Modifiers::NONE,
                ),
                false => click_middle(editor),
            };
            sample(&mut editor);
            assert!(editor.core.document.edit.recipe().masks.is_empty());
            assert!(
                editor.waiting_shape().is_some(),
                "boxed {boxed}: gave up waiting"
            );
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
            sample(&mut editor);
            editor.core.document.edit.recipe().masks.len()
        })
        .collect();
    assert_eq!(made, [1, 1]);
}

/// A new Color Range keeps waiting for its first sample when the heal that sample
/// asked for finishes before the sample is handled: the sample was still not taken.
/// Made again, it makes the mask.
#[test]
fn a_heal_finishing_before_the_sample_is_handled_keeps_the_color_range_waiting() {
    use crate::app::develop::tools::infrared_dust::HEAL_AT_ONCE;
    use crate::app::develop::tools::mask_tool::Kind;
    HEAL_AT_ONCE.set(true);
    let made: Vec<usize> = [true, false]
        .into_iter()
        .map(|boxed| {
            let ctx = egui::Context::default();
            let (mut editor, _, _) = masking_on_scan(&ctx, 1600, 1200, 50., vec![]);
            in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
            let sample = |editor: &mut Editor| match boxed {
                true => drag_box(
                    editor,
                    Pos2::new(96., 96.),
                    Pos2::new(104., 104.),
                    egui::Modifiers::NONE,
                ),
                false => click_middle(editor),
            };
            sample(&mut editor);
            assert!(editor.core.document.edit.recipe().masks.is_empty());
            assert!(
                editor.waiting_shape().is_some(),
                "boxed {boxed}: gave up waiting"
            );
            sample(&mut editor);
            editor.core.document.edit.recipe().masks.len()
        })
        .collect();
    HEAL_AT_ONCE.set(false);
    assert_eq!(made, [1, 1]);
}

fn mask_palette_harness(
    masks: Vec<crate::model::masks::MaskGroup>,
) -> egui_kittest::Harness<'static, Option<Editor>> {
    let size = egui::vec2(1600., 950.);
    let mut h = egui_kittest::Harness::builder()
        .with_size(size)
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, editor: &mut Option<Editor>| {
                if let Some(editor) = editor {
                    editor.draw(ui);
                }
            },
            None,
        );
    let mut editor = masking_on_photo(&h.ctx, masks);
    editor.core.module = Module::Develop;
    editor.onboarding.visible = false;
    *h.state_mut() = Some(editor);
    h.set_size(size);
    h.run_steps(5);
    h
}

#[test]
fn mask_palette_docks_and_leaves_the_empty_drawer_and_brush_controls_in_place() {
    use crate::app::preferences::session::Session;
    use egui_kittest::kittest::Queryable;

    let mut h = mask_palette_harness(vec![]);
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("session.json");
    h.state_mut()
        .as_mut()
        .unwrap()
        .core
        .session
        .set_file(Some(file.clone()));
    let saved = || -> Session { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    assert!(h.query_by_label("Float Masks").is_none());
    assert!(h.query_by_label("Dock Masks").is_none());
    h.get_by_label("New Brush mask").click();
    h.run_steps(4);

    let docked_list = h.get_by_label("Create New Mask").rect();
    let docked_brush = h.get_by_label("Density").rect();
    assert!(h.query_by_label("Dock Masks").is_none());
    h.get_by_label("Float Masks").click();
    h.run_steps(5);

    let floated_list = h.get_by_label("Create New Mask").rect();
    assert!(floated_list.right() < docked_list.left());
    let floated_brush = h.get_by_label("Density").rect();
    assert_eq!(docked_brush.x_range(), floated_brush.x_range());
    for field in ["Size", "Feather", "Flow", "Density"] {
        assert!(h.get_by_label(field).rect().left() > floated_list.right());
    }

    h.set_size(egui::vec2(940., 950.));
    h.run_steps(5);
    assert!(h.query_by_label("Dock Masks").is_none());
    assert!(h.get_by_label("Create New Mask").rect().is_positive());
    assert!(saved().masks_floating, "a narrow window is temporary");
    h.set_size(egui::vec2(1600., 950.));
    h.run_steps(5);
    assert!(h.query_by_label("Dock Masks").is_some());

    h.get_by_label("Dock Masks").click();
    h.run_steps(5);
    assert!(h.query_by_label("Dock Masks").is_none());
    assert_eq!(h.get_by_label("Create New Mask").rect(), docked_list);
    assert!(!saved().masks_floating, "an explicit dock is saved");
    h.get_by_label("Float Masks").click();
    h.run_steps(5);
    let ctx = h.ctx.clone();
    in_edit_frame(&ctx, h.state_mut().as_mut().unwrap(), |e| {
        e.change_edit(None, |recipe| recipe.masks.clear());
    });
    h.run_steps(5);
    assert!(h.query_by_label("Float Masks").is_none());
    assert!(h.query_by_label("Dock Masks").is_none());
    assert!(h.query_by_label("New Brush mask").is_some());
    let relaunched = Editor::with_context(&egui::Context::default(), None, saved(), None);
    assert!(
        relaunched.core.session.masks_floating,
        "an empty photo does not change the preference restored at launch"
    );
}

#[test]
fn dragging_the_mask_palette_does_not_paint_the_photo() {
    use crate::model::masks::MaskShape;
    use egui_kittest::kittest::Queryable;
    let mut h = mask_palette_harness(vec![brush_mask("Face")]);
    h.get_by_label("Float Masks").click();
    h.run_steps(5);
    let position = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        h.ctx
            .memory(|m| m.area_rect(egui::Id::new("develop-mask-palette")))
            .expect("mask palette rect")
    };
    let before = position(&h);
    for label in ["Dock Masks", "Create New Mask", "Show Overlay"] {
        let button = h.get_by_label(label).rect().center();
        let off_button = button + egui::vec2(-400., 200.);
        h.hover_at(button);
        h.step();
        h.drag_at(button);
        h.step();
        assert_ne!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Grabbing
        );
        h.hover_at(off_button);
        h.run_steps(2);
        h.drop_at(off_button);
        h.run_steps(2);
        assert_eq!(position(&h), before, "moving off {label} cancels the click");
    }
    let dock = h.get_by_label("Dock Masks").rect();
    h.hover_at(dock.center());
    h.run_steps(2);
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::PointingHand
    );
    // The grip sits just left of the title, on the same line as the dock icon.
    let from = Pos2::new(before.left() + 19., dock.center().y);
    let to = from + egui::vec2(-140., 65.);
    h.hover_at(from + egui::vec2(48., 0.));
    h.run_steps(2);
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Grab
    );
    h.input_mut()
        .events
        .extend([egui::Event::PointerMoved(from), primary(from, true)]);
    h.run_steps(2);
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Grabbing
    );
    assert_eq!(
        position(&h),
        before,
        "motion before the press is not part of the drag"
    );
    for step in 1..=4 {
        h.hover_at(from.lerp(to, step as f32 / 4.));
        h.run_steps(2);
    }
    h.drop_at(to);
    h.run_steps(3);
    assert!(position(&h).left() < before.left() - 100.);
    let e = h.state().as_ref().unwrap();
    let recipe = e.core.document.edit.recipe();
    assert_eq!(recipe.masks.len(), 1);
    let MaskShape::Brush { strokes } = &recipe.masks[0].components[0].shape else {
        panic!("expected a brush component");
    };
    assert!(
        strokes.is_empty(),
        "dragging the palette leaves the mask alone"
    );
}

#[test]
fn double_clicking_a_shifted_floating_mask_row_does_not_paint_the_photo() {
    use crate::model::masks::MaskShape;
    use egui_kittest::kittest::Queryable;
    let mut face = brush_mask("Face");
    face.components = vec![face.components[0].clone(); 5];
    let mut h = mask_palette_harness(vec![face, brush_mask("Backdrop")]);
    h.get_by_label("Float Masks").click();
    // Let the click that floated the list age out of egui's click sequence.
    h.run_steps(14);
    let row = h.get_by_label("Backdrop").rect();
    let at = Pos2::new(row.left() + 36., row.center().y);
    let click = |h: &mut egui_kittest::Harness<'_, Option<Editor>>| {
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.input_mut().events.push(primary(at, true));
        h.step();
        h.input_mut().events.push(primary(at, false));
        h.step();
    };
    click(&mut h);
    h.run_steps(2);
    let palette = h
        .ctx
        .memory(|m| m.area_rect(egui::Id::new("develop-mask-palette")))
        .unwrap();
    assert!(
        at.y > palette.bottom(),
        "the palette shrinks above its old row"
    );
    assert!(
        h.state()
            .as_ref()
            .unwrap()
            .view
            .shown_rect
            .unwrap()
            .contains(at),
        "the old row is now over the photo"
    );
    click(&mut h);
    h.run_steps(2);

    let editor = h.state().as_ref().unwrap();
    assert_eq!(editor.selected_mask(), Some(1));
    assert!(editor.view.masking.is_renaming());
    let MaskShape::Brush { strokes } =
        &editor.core.document.edit.recipe().masks[1].components[0].shape
    else {
        panic!("expected a brush component");
    };
    assert!(strokes.is_empty(), "the rename click landed on the photo");

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.step();
    h.input_mut()
        .events
        .push(egui::Event::Text("Backdrop light".into()));
    h.step();
    h.set_size(egui::vec2(940., 950.));
    h.run_steps(4);
    assert!(h.query_by_label("Dock Masks").is_none());
    assert!(h.state().as_ref().unwrap().view.masking.is_renaming());
    h.key_press(egui::Key::End);
    h.step();
    h.input_mut()
        .events
        .push(egui::Event::Text(" softened".into()));
    h.step();
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let masks = &h
        .state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks;
    assert_eq!(masks[1].name, "Backdrop light softened");
}

#[test]
fn turning_the_lights_down_or_clicking_done_hides_the_mask_palette() {
    use crate::app::shell::lights::Lights;
    use egui_kittest::kittest::Queryable;

    let mut h = mask_palette_harness(vec![brush_mask("Face")]);
    for group in 0..4 {
        super::MaskTool::set_group_collapsed(&h.ctx, group, true);
    }
    h.get_by_label("Float Masks").click();
    h.run_steps(5);
    for lights in [Lights::Dim, Lights::Off, Lights::On] {
        h.state_mut().as_mut().unwrap().core.lights = lights;
        h.step();
        assert_eq!(
            h.query_by_label("Dock Masks").is_some(),
            lights == Lights::On
        );
        assert!(h.state().as_ref().unwrap().core.session.masks_floating);
    }

    h.get_by_label("Show Overlay").click();
    h.run_steps(2);
    assert!(!h.state().as_ref().unwrap().mask_overlay_on());
    h.get_by_label("Done").click();
    // Done is processed by the drawer during the same frame the canvas draws.
    h.step();
    assert!(
        !h.state()
            .as_ref()
            .unwrap()
            .view
            .is(crate::app::develop::state::Tool::Mask)
    );
    assert!(h.query_by_label("Dock Masks").is_none());
}

#[test]
fn mask_filters_sit_above_tone_with_unified_header_quick_add_and_solo_mode() {
    use crate::app::extensions::filters::{FilterDescriptor, FilterExtensionState};
    use crate::app::ui::widgets::{SectionGroup, SectionSide};
    use egui_kittest::kittest::Queryable;
    use rawmakase_extensions::protocol::manifest::{
        Filter, FilterParam, FilterParamControl, FilterPassKind, FilterScope,
        FilterStage as ManifestStage, MaskBlend as ManifestMaskBlend,
    };

    let desc = FilterDescriptor {
        extension_id: "dev.jane.portrait".into(),
        extension_name: "Portrait Tools".into(),
        state: FilterExtensionState::Enabled,
        compile_error: None,
        spec: Filter {
            id: "even-skin".into(),
            name: "Even Skin Tone".into(),
            description: None,
            stage: ManifestStage::Finish,
            scope: FilterScope::Mask,
            mask_blend: Some(ManifestMaskBlend::Auto),
            hdr: false,
            params_version: 1,
            kind: Some(FilterPassKind::Point),
            reach: None,
            entry: None,
            gpu: "filters/skin.wgsl".into(),
            cpu: "filters/skin.wasm".into(),
            buffers: Vec::new(),
            passes: Vec::new(),
            params: vec![FilterParam {
                id: "amount".into(),
                name: "Evenness".into(),
                control: FilterParamControl::Slider([0.0, 100.0]),
                default: serde_json::json!(45.0),
                step: Some(1.0),
                unit: Some("%".into()),
                centred: false,
                section: None,
                visible_when: None,
                help: None,
            }],
        },
    };

    let mut desc_opt = Some(desc);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::Vec2::new(320., 1100.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core
                        .extensions
                        .filters
                        .register_for_test(desc_opt.take().unwrap(), None);
                    e.core.document.edit.setup_mut().masks =
                        vec![brush_mask("Face"), brush_mask("Sky")];
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.select_mask(Some(0), Some(0));
                    e
                });
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                editor.mask_panel(ui);
                editor.reconcile_view();
            },
            None,
        );
    h.run_steps(4);

    // 1. Filters header sits directly above Tone and shares its left edge and height.
    let filters_rect = h.get_by_label("Filters").rect();
    let tone_rect = h.get_by_label("Tone").rect();
    assert!(
        filters_rect.bottom() < tone_rect.top(),
        "Filters ({filters_rect:?}) must appear above Tone ({tone_rect:?})"
    );
    assert!(
        (filters_rect.left() - tone_rect.left()).abs() < 0.5,
        "Filters left edge ({}) must align with Tone ({})",
        filters_rect.left(),
        tone_rect.left()
    );
    assert!(
        (filters_rect.height() - tone_rect.height()).abs() < 0.5,
        "Filters height ({}) must match Tone ({})",
        filters_rect.height(),
        tone_rect.height()
    );

    // 2. When empty, Filters starts collapsed with the compact `+` Add Filter button
    //    aligned to the right edge of the header row (no `+ Add Filter` body button yet).
    assert!(h.query_by_label("+ Add Filter").is_none());
    let add_rect = h.get_by_label("Add Filter").rect();
    assert!(
        (add_rect.center().y - filters_rect.center().y).abs() < 1.0,
        "Header `+` button ({add_rect:?}) must be vertically centred in Filters header ({filters_rect:?})"
    );
    assert!(
        (add_rect.right() - (tone_rect.right() - 2.0)).abs() < 1.0,
        "Header `+` button right edge ({}) should align with the header's trailing slot ({})",
        add_rect.right(),
        tone_rect.right() - 2.0
    );

    // 3. Clicking the header `+` button and picking a filter adds it and auto-opens Filters
    //    without pinning `"Mask: Filters"` into `expanded` for empty masks.
    h.get_by_label("Add Filter").click();
    h.run_steps(4);
    h.get_by_label("Even Skin Tone  (Finish)").click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Evenness").is_some(),
        "picking a filter from the collapsed header `+` menu must auto-open Filters"
    );
    assert!(
        h.query_by_label("Reset Filters").is_some(),
        "Reset Filters button must appear once a filter is added"
    );

    // 3b. Switching to a second empty mask keeps Filters collapsed with its `+` quick-add.
    h.state_mut()
        .as_mut()
        .unwrap()
        .select_mask(Some(1), Some(0));
    h.run_steps(4);
    assert!(
        h.query_by_label("+ Add Filter").is_none(),
        "empty Mask 2 must still start with Filters collapsed after quick-add on Mask 1"
    );
    assert!(h.query_by_label("Add Filter").is_some());

    // 3c. Enabling Solo Mode from Tone on empty Mask 2 must not pollute `collapsed` with
    //     `"Mask: Filters"`, so switching back to filtered Mask 1 still shows Filters open
    //     once Solo Mode is turned off.
    let tone_pos = h.get_by_label("Tone").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);
    // Turn Solo Mode back off before switching to Mask 1.
    let tone_pos = h.get_by_label("Tone").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);

    h.state_mut()
        .as_mut()
        .unwrap()
        .select_mask(Some(0), Some(0));
    h.run_steps(4);
    assert!(
        h.query_by_label("Evenness").is_some(),
        "filtered Mask 1 must still open Filters after Solo Mode ran on empty Mask 2"
    );

    // 4. Solo Mode: right-clicking Filters -> Solo Mode collapses Tone, Color, Presence, Detail.
    let filters_pos = h.get_by_label("Filters").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: filters_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: filters_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);
    assert!(h.query_by_label("Evenness").is_some());
    assert!(h.query_by_label("Exposure").is_none());

    // 5. Opening Tone in Solo Mode collapses Filters.
    h.get_by_label("Tone").click();
    h.run_steps(4);
    assert!(h.query_by_label("Exposure").is_some());
    assert!(
        h.query_by_label("Evenness").is_none(),
        "opening Tone in Solo Mode must collapse Filters"
    );
}

#[test]
fn mask_color_grading_position_history_reset_isolation_solo_and_context() {
    use crate::app::ui::widgets::{SectionGroup, SectionSide};
    use crate::model::color_grading::ColorGrading;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(340., 2200.))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, state: &mut Option<Editor>| {
                let e = state.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.core.document.edit.setup_mut().masks = vec![
                        MaskGroup {
                            name: "Mask 1".into(),
                            components: vec![MaskComponent::new(MaskShape::Linear {
                                from: [0.5, 0.2],
                                to: [0.5, 0.8],
                            })],
                            ..Default::default()
                        },
                        MaskGroup {
                            name: "Mask 2".into(),
                            components: vec![MaskComponent::new(MaskShape::Linear {
                                from: [0.2, 0.5],
                                to: [0.8, 0.5],
                            })],
                            ..Default::default()
                        },
                    ];
                    e.select_mask(Some(0), Some(0));
                    e
                });
                let _peek = crate::app::ui::widgets::PeekScope::allow(ui);
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                e.mask_panel(ui);
                e.reconcile_view();
            },
            None,
        );
    h.run_steps(3);

    // 1. Color Grading sits between Color and Presence, collapsed by default on an ungraded mask.
    let color_rect = h.get_by_label("Color").rect();
    let grading_rect = h.get_by_label("Color Grading").rect();
    let presence_rect = h.get_by_label("Presence").rect();
    assert!(color_rect.bottom() <= grading_rect.top());
    assert!(grading_rect.bottom() <= presence_rect.top());
    assert!(
        (color_rect.left() - grading_rect.left()).abs() < 1.
            && (grading_rect.left() - presence_rect.left()).abs() < 1.,
        "Color Grading header must align with sibling subsection headers ({color_rect:?}, {grading_rect:?}, {presence_rect:?})"
    );
    assert!(
        h.query_by_label("Shadow Hue").is_none(),
        "default mask Color Grading must start collapsed"
    );
    assert!(h.query_by_label("Reset Color Grading").is_none());

    // 2. Expand Color Grading, drag Blending slider, and verify History step naming & single Undo.
    h.get_by_label("Color Grading").click();
    h.run_steps(3);
    assert!(h.query_by_label("Shadow Hue").is_some());
    assert!(h.query_by_label("Blending").is_some());

    // Edit Shadow Hue via DragValue drag to verify Mask-prefixed History step and per-mask isolation.
    let shadow_hue_rect = h.get_by_label("Shadow Hue").rect();
    let start = shadow_hue_rect.center();
    let mid = start + egui::vec2(30., 0.);
    let end = start + egui::vec2(60., 0.);
    h.input_mut().events.push(egui::Event::PointerMoved(start));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.step();
    assert!(
        h.state().as_ref().unwrap().view.masking.dragging_slider(),
        "dragging Shadow Hue field must hide the mask overlay"
    );
    h.input_mut().events.push(egui::Event::PointerMoved(end));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);

    {
        let e = h.state().as_ref().unwrap();
        assert!(!e.view.masking.dragging_slider());
        assert!(
            e.core.document.edit.recipe().masks[0]
                .adjust
                .grading
                .shadows[0]
                > 0.
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[1].adjust.grading,
            ColorGrading::default(),
            "Mask 2 grading must stay isolated from Mask 1"
        );
        let (history, _) = e.core.document.edit.history().steps();
        assert_eq!(history.len(), 1, "drag must coalesce into one History step");
        assert!(
            history[0].name.starts_with("Mask 1: Shadow Hue"),
            "unexpected step name: {:?}",
            history[0].name
        );
    }

    // 3. Edit Texture in Presence right below Color Grading to verify edit_context was restored.
    let texture_rect = h.get_by_label("Texture").rect();
    let t_start = egui::pos2(texture_rect.center().x, texture_rect.center().y);
    let t_end = t_start + egui::vec2(25., 0.);
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(t_start));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: t_start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerMoved(t_end));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: t_end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    {
        let e = h.state().as_ref().unwrap();
        let (steps, _) = e.core.document.edit.history().steps();
        let last = steps.last().unwrap();
        assert_eq!(
            last.name, "Mask 1: Texture",
            "Presence below Color Grading must keep Mask 1 edit context"
        );
    }

    // 4. Reset Color Grading aligns with the Color Grading header and resets only grading,
    // preserving Texture, with its own History step.
    let reset_grading = h.get_by_label("Reset Color Grading");
    let grading_header = h.get_by_label("Color Grading").rect();
    assert!(
        (grading_header.center().y - reset_grading.rect().center().y).abs() < 1.,
        "Reset Color Grading must sit on the Color Grading header's vertical middle"
    );
    reset_grading.click();
    h.run_steps(3);
    {
        let e = h.state().as_ref().unwrap();
        let m0 = &e.core.document.edit.recipe().masks[0];
        assert!(m0.adjust.grading.is_default());
        assert!(
            m0.adjust.texture != 0.,
            "Reset Color Grading must keep Texture"
        );
        let (steps, _) = e.core.document.edit.history().steps();
        let last = steps.last().unwrap();
        assert_eq!(last.name, "Mask 1: Reset Color Grading");
    }

    // Undo restores the grading cleanly.
    h.state_mut().as_mut().unwrap().undo();
    h.run_steps(2);
    assert!(
        !h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[0]
            .adjust
            .grading
            .is_default()
    );

    // 5. Solo Mode: right-clicking Color Grading -> Solo Mode closes Tone, Color, Presence, Detail.
    let cg_pos = h.get_by_label("Color Grading").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: cg_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: cg_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.get_by_label("Solo Mode").click();
    h.run_steps(3);
    assert!(h.query_by_label("Shadow Hue").is_some());
    assert!(h.query_by_label("Exposure").is_none());
    assert!(h.query_by_label("Texture").is_none());

    // Opening Tone in Solo Mode collapses Color Grading.
    h.get_by_label("Tone").click();
    h.run_steps(3);
    assert!(h.query_by_label("Exposure").is_some());
    assert!(
        h.query_by_label("Shadow Hue").is_none(),
        "opening Tone in Solo Mode must collapse Color Grading"
    );

    // Turning Solo Mode back off must immediately restore Color Grading's
    // OpenWhenEdited default on a graded mask (Solo Mode must not pollute
    // session-persisted `collapsed_sections`).
    let tone_pos = h.get_by_label("Tone").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: tone_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.get_by_label("Solo Mode").click();
    h.run_steps(3);
    assert!(
        h.query_by_label("Shadow Hue").is_some(),
        "turning Solo Mode off must restore OpenWhenEdited for a graded mask"
    );
}

/// Regression tests for mask Color Grading edge cases:
/// 1. Pressing Escape while dragging a 3-Way H/S/L `DragValue` cancels the drag
///    and restores the value without exiting Masking or committing History.
/// 2. Hiding the panel mid-wheel-drag does not leave `dragging_slider` stuck true.
/// 3. Enabling Solo Mode from an auto-opened Color Grading header keeps it as
///    the active soloed section when switching to an ungraded mask or resetting.
#[test]
fn mask_color_grading_escape_fields_stale_drag_and_auto_open_solo() {
    use crate::app::develop::panels::color_grading::GradingView;
    use crate::app::ui::widgets::{SectionGroup, SectionSide};
    use crate::model::color_grading::{ColorGrading, Region};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let initial = ColorGrading {
        shadows: [0.25, 0.2, 0.15],
        ..Default::default()
    };

    // --- 1. Escape while dragging 3-Way Hue & Luminance DragValues ---
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(340., 1600.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, state: &mut Option<Editor>| {
                let e = state.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.core.document.edit.setup_mut().masks = vec![
                        MaskGroup {
                            name: "Mask 1".into(),
                            components: vec![MaskComponent::new(MaskShape::Linear {
                                from: [0.5, 0.2],
                                to: [0.5, 0.8],
                            })],
                            adjust: crate::model::masks::LocalAdjust {
                                grading: initial,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                        MaskGroup {
                            name: "Mask 2".into(),
                            components: vec![MaskComponent::new(MaskShape::Linear {
                                from: [0.2, 0.5],
                                to: [0.8, 0.5],
                            })],
                            ..Default::default()
                        },
                    ];
                    e.select_mask(Some(0), Some(0));
                    e
                });
                let _peek = crate::app::ui::widgets::PeekScope::allow(ui);
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                crate::app::ui::widgets::take_slider_escape(ui.ctx());
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    e.view.set_tool(crate::app::develop::state::Tool::None);
                }
                e.mask_panel(ui);
                e.reconcile_view();
            },
            None,
        );
    h.run_steps(3);

    // Mask 1 is already graded so Color Grading auto-opens.
    for label in ["Shadow Hue", "Shadows Luminance"] {
        let start = h.get_by_label(label).rect().center();
        let drag_to = start + egui::vec2(45., 0.);
        h.input_mut().events.push(egui::Event::PointerMoved(start));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(drag_to));
        h.step();
        assert!(
            h.state().as_ref().unwrap().view.masking.dragging_slider(),
            "dragging {label} must hide the mask overlay"
        );
        assert_ne!(
            h.state()
                .as_ref()
                .unwrap()
                .core
                .document
                .edit
                .recipe()
                .masks[0]
                .adjust
                .grading
                .shadows,
            initial.shadows
        );

        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: drag_to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
        let e = h.state().as_ref().unwrap();
        assert!(
            e.view.is(crate::app::develop::state::Tool::Mask),
            "Escape during {label} drag must not exit Masking"
        );
        assert!(
            !e.view.masking.dragging_slider(),
            "Escape during {label} drag must restore mask overlay"
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[0]
                .adjust
                .grading
                .shadows,
            initial.shadows,
            "Escape during {label} drag must revert the value"
        );
        assert!(
            e.core.document.edit.history().steps().0.is_empty(),
            "cancelled {label} drag must not record a History step"
        );
    }

    // --- 2. Enabling Solo Mode from an auto-opened Color Grading header ---
    let cg_pos = h.get_by_label("Color Grading").rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: cg_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: cg_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.get_by_label("Solo Mode").click();
    h.run_steps(3);
    assert!(h.query_by_label("Shadow Hue").is_some());
    assert!(h.query_by_label("Exposure").is_none());

    // Switching to ungraded Mask 2 must keep Color Grading open as the soloed section.
    h.state_mut()
        .as_mut()
        .unwrap()
        .select_mask(Some(1), Some(0));
    h.run_steps(3);
    assert!(
        h.query_by_label("Shadow Hue").is_some(),
        "Color Grading must stay open as the active soloed section on an ungraded mask"
    );

    // --- 3. Hiding the panel mid-wheel-drag must not leave dragging_slider stuck true ---
    let mut h_drag = egui_kittest::Harness::builder()
        .with_size(egui::vec2(340., 900.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, state: &mut (Option<Editor>, bool)| {
                let (slot, show_panel) = state;
                let e = slot.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.view.masking.grading_view = GradingView::Single(Region::Shadows);
                    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
                        name: "Mask 1".into(),
                        components: vec![MaskComponent::new(MaskShape::Linear {
                            from: [0.5, 0.2],
                            to: [0.5, 0.8],
                        })],
                        adjust: crate::model::masks::LocalAdjust {
                            grading: initial,
                            ..Default::default()
                        },
                        ..Default::default()
                    }];
                    e.select_mask(Some(0), Some(0));
                    e
                });
                if *show_panel {
                    let _peek = crate::app::ui::widgets::PeekScope::allow(ui);
                    let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                    e.mask_panel(ui);
                    e.reconcile_view();
                }
            },
            (None, true),
        );
    for i in 0..4 {
        super::MaskTool::set_group_collapsed(&h_drag.ctx, i, true);
    }
    h_drag.run_steps(3);
    let hue_rect = h_drag.get_by_label("Hue").rect();
    let wheel_center = egui::pos2(170., hue_rect.top() - 105.);
    let drag_to = wheel_center + egui::vec2(50., 0.);
    h_drag
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(wheel_center));
    h_drag.step();
    h_drag.input_mut().events.push(egui::Event::PointerButton {
        pos: wheel_center,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h_drag.step();
    h_drag
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(drag_to));
    h_drag.step();
    assert!(
        h_drag
            .state()
            .0
            .as_ref()
            .unwrap()
            .view
            .masking
            .dragging_slider(),
        "wheel drag must be active before hiding panel"
    );
    // Hide the panel while pointer is still down, release pointer off-panel, then show again.
    h_drag.state_mut().1 = false;
    h_drag.step();
    h_drag.input_mut().events.push(egui::Event::PointerButton {
        pos: drag_to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h_drag.run_steps(2);
    h_drag.state_mut().1 = true;
    h_drag.run_steps(3);
    assert!(
        !h_drag
            .state()
            .0
            .as_ref()
            .unwrap()
            .view
            .masking
            .dragging_slider(),
        "stale WheelDrag must clear after panel returns with mouse released"
    );
}

#[test]
fn escape_cancels_mask_color_grading_wheel_drag_without_exiting_masking() {
    use crate::app::develop::panels::color_grading::GradingView;
    use crate::app::ui::widgets::{SectionGroup, SectionSide};
    use crate::model::color_grading::{ColorGrading, Region};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let initial = ColorGrading {
        shadows: [0.25, 0.2, 0.],
        ..Default::default()
    };
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(340., 900.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, state: &mut Option<Editor>| {
                let e = state.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e.view.masking.grading_view = GradingView::Single(Region::Shadows);
                    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
                        name: "Mask 1".into(),
                        components: vec![MaskComponent::new(MaskShape::Linear {
                            from: [0.5, 0.2],
                            to: [0.5, 0.8],
                        })],
                        adjust: crate::model::masks::LocalAdjust {
                            grading: initial,
                            ..Default::default()
                        },
                        ..Default::default()
                    }];
                    e.select_mask(Some(0), Some(0));
                    e
                });
                let _peek = crate::app::ui::widgets::PeekScope::allow(ui);
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                crate::app::ui::widgets::take_slider_escape(ui.ctx());
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    e.view.set_tool(crate::app::develop::state::Tool::None);
                }
                e.mask_panel(ui);
                e.reconcile_view();
            },
            None,
        );
    for i in 0..4 {
        super::MaskTool::set_group_collapsed(&h.ctx, i, true);
    }
    h.run_steps(3);

    // Locate the large Shadows wheel centered horizontally right above the "Hue" slider in Single view.
    let hue_rect = h.get_by_label("Hue").rect();
    let wheel_center = egui::pos2(170., hue_rect.top() - 105.);
    let drag_to = wheel_center + egui::vec2(60., 0.);

    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(wheel_center));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: wheel_center,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(drag_to));
    h.step();

    // Mid-drag: value moved and mask overlay is suppressed.
    {
        let e = h.state().as_ref().unwrap();
        assert!(
            e.view.masking.dragging_slider(),
            "wheel drag must hide the mask overlay"
        );
        assert_ne!(
            e.core.document.edit.recipe().masks[0]
                .adjust
                .grading
                .shadows,
            initial.shadows
        );
    }

    // Press Escape while dragging: cancels drag, restores initial value, stays in Masking!
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: drag_to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);

    let e = h.state().as_ref().unwrap();
    assert!(
        e.view.is(crate::app::develop::state::Tool::Mask),
        "Escape during a wheel drag must not exit Masking"
    );
    assert_eq!(
        e.core.document.edit.recipe().masks[0]
            .adjust
            .grading
            .shadows,
        initial.shadows,
        "Escape must restore pre-drag wheel values"
    );
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        0,
        "cancelled wheel drag must leave no History step"
    );
}

#[test]
fn mask_curve_section_toggles_auto_expands_respects_solo_mode_and_resets() {
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{LocalCurves, MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let grad = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0., 0.],
            to: [0., 1.],
        })
    };
    let mut curved = MaskGroup {
        name: "Sky".into(),
        components: vec![grad()],
        ..Default::default()
    };
    curved.curves.master = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.72], [1., 1.]],
        ..Default::default()
    };
    curved.curves.refine_saturation = 0.6;
    let plain = MaskGroup {
        name: "Plain".into(),
        components: vec![grad()],
        ..Default::default()
    };

    let mut h = mask_palette_harness(vec![plain, curved]);
    h.set_size(egui::vec2(1600., 1150.));
    // Collapse Tone and Color so Curve sits cleanly in view.
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 0, true);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 1, true);
    h.run_steps(4);

    fn mask_curve_hdr<'a>(
        h: &'a egui_kittest::Harness<'_, Option<Editor>>,
    ) -> egui_kittest::Node<'a> {
        h.query_all_by_label("Curve")
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("Masking Curve subsection header must be visible")
    }

    // 1. Plain mask starts with Curve collapsed (no Point curve canvas visible, no histogram requested).
    assert!(mask_curve_hdr(&h).rect().left() > 800.);
    assert!(h.query_by_label("Point curve").is_none());
    assert!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .curve_histogram
            .is_released()
    );

    // 2. Clicking Curve header toggles it open (using set_section_open_explicit) and keeps curve_histogram active.
    mask_curve_hdr(&h).click();
    h.run_steps(4);
    assert!(h.query_by_label("Point curve").is_some());
    assert!(
        !h.state()
            .as_ref()
            .unwrap()
            .core
            .curve_histogram
            .is_released(),
        "open Mask: Curve must keep curve_histogram active across frames"
    );

    // 3. Clicking Curve header again collapses it and clears curve_histogram.
    mask_curve_hdr(&h).click();
    h.run_steps(4);
    assert!(h.query_by_label("Point curve").is_none());
    assert!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .curve_histogram
            .is_released()
    );

    // 4. Switching to curved Mask 2 auto-expands Curve because curves are non-default,
    //    and Reset Curve resets both curve and refine_saturation in one History step.
    h.state_mut()
        .as_mut()
        .unwrap()
        .select_mask(Some(1), Some(0));
    h.run_steps(4);
    assert!(h.query_by_label("Point curve").is_some());
    assert!(h.query_by_label("Reset Curve").is_some());

    // Verify Point Curve stacked control aligns with curve canvas edges, plus Channel label alignment.
    let curve_rect = h.get_by_label("Point curve").rect();
    let preset_label_rect = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "Point Curve")
        .rect();
    let dropdown_rect = h
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Point Curve")
        .rect();
    assert!(
        (preset_label_rect.left() - curve_rect.left()).abs() <= 2.0
            && (dropdown_rect.left() - curve_rect.left()).abs() <= 2.0
            && (dropdown_rect.right() - curve_rect.right()).abs() <= 2.0
            && preset_label_rect.bottom() <= dropdown_rect.top() + 1.0,
        "Point Curve stacked control must align with curve canvas edges: label={preset_label_rect:?} dropdown={dropdown_rect:?} curve={curve_rect:?}"
    );
    let channel_label_rect = h.get_by_label("Channel").rect();
    let rgb_dot_rect = h.get_by_label("RGB").rect();
    assert!(
        (channel_label_rect.center().y - rgb_dot_rect.center().y).abs() <= 2.0,
        "Channel label must sit on the vertical middle of the channel dots: {channel_label_rect:?} vs {rgb_dot_rect:?}"
    );

    // Click Reset Curve header button.
    h.get_by_label("Reset Curve").click();
    h.run_steps(4);
    {
        let e = h.state().as_ref().unwrap();
        assert_eq!(
            e.core.document.edit.recipe().masks[1].curves,
            LocalCurves::default()
        );
        let (steps, applied) = e.core.document.edit.history().steps();
        assert_eq!(applied, 2);
        assert_eq!(steps[1].name, "Sky: Reset Curve");
    }

    // 5. Undo brings back the curve; Solo Mode from Curve collapses Tone.
    h.state_mut().as_mut().unwrap().undo();
    h.run_steps(4);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 0, false);
    h.run_steps(4);
    assert!(h.query_by_label("Exposure").is_some());
    let curve_hdr = mask_curve_hdr(&h).rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: curve_hdr,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: curve_hdr,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);
    assert!(h.query_by_label("Point curve").is_some());
    assert!(
        h.query_by_label("Exposure").is_none(),
        "Solo Mode from Curve must collapse Tone"
    );
}

#[test]
fn mask_curve_delete_key_removes_point_not_mask_and_escape_cancels_drag() {
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let mut mask = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 0.],
            to: [0., 1.],
        })],
        ..Default::default()
    };
    mask.curves.master = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.5], [1., 1.]],
        ..Default::default()
    };
    let mut h = mask_palette_harness(vec![mask]);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 0, true);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 1, true);
    h.run_steps(4);

    // 1. Click middle point on the curve canvas to focus & select it.
    let rect = h.get_by_label("Point curve").rect().shrink(5.);
    let mid = rect.center();
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    assert!(
        crate::app::ui::widgets::tone_curve_has_focus(&h.ctx),
        "clicking curve canvas must focus it"
    );

    // Pressing Delete removes the selected curve point and does NOT delete the mask.
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    {
        let e = h.state().as_ref().unwrap();
        assert_eq!(
            e.core.document.edit.recipe().masks.len(),
            1,
            "mask must not be deleted"
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[0]
                .curves
                .master
                .points
                .len(),
            2,
            "Delete key must remove the selected middle point"
        );
    }

    // 2. Start dragging a new point on the curve, verify overlay hides during drag,
    //    then press Escape mid-drag: curve reverts and Masking stays open!
    let before_drag = h
        .state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks[0]
        .curves
        .master
        .clone();
    let start = rect.center();
    let dragged_to = Pos2::new(start.x, start.y - 40.);
    h.input_mut().events.push(egui::Event::PointerMoved(start));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(dragged_to));
    h.run_steps(2);
    {
        let e = h.state().as_ref().unwrap();
        assert!(
            e.core.document.edit.recipe().masks[0].curves.master != before_drag,
            "dragging must modify the curve live"
        );
        assert!(
            matches!(e.overlay(), crate::app::worker::Overlay::None),
            "mask red overlay must hide while dragging a curve point"
        );
    }

    // Press Escape while holding pointer down: cancels drag, restores curve, keeps Mask tool open.
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: dragged_to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    {
        let e = h.state().as_ref().unwrap();
        assert!(
            e.view.is(crate::app::develop::state::Tool::Mask),
            "Escape mid-curve-drag must not close Masking"
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[0].curves.master,
            before_drag,
            "Escape mid-curve-drag must revert curve to pre-drag state"
        );
    }
}

#[test]
fn mask_curve_preset_menu_and_refine_saturation_do_not_touch_global_tone_curve() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use crate::model::panels::{Panel, PanelState};
    use egui_kittest::kittest::Queryable;

    let mut mask = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 0.],
            to: [0., 1.],
        })],
        ..Default::default()
    };
    mask.curves.refine_saturation = 0.75;
    let mut h = mask_palette_harness(vec![mask]);
    h.set_size(egui::vec2(1600., 1150.));
    {
        let e = h.state_mut().as_mut().unwrap();
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::ToneCurve, PanelState::Off);
        e.core
            .document
            .edit
            .setup_mut()
            .panels
            .set(Panel::Masks, PanelState::Off);
    }
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 0, true);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 1, true);
    h.run_steps(4);

    // Choose Medium Contrast from the mask's Point Curve dropdown.
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Point Curve")
        .click();
    h.run_steps(4);
    h.get_by_label("Medium Contrast").click();
    h.run_steps(4);
    {
        let e = h.state().as_ref().unwrap();
        let r = e.core.document.edit.recipe();
        assert_eq!(r.panels.state(Panel::Masks), PanelState::On);
        assert_eq!(
            r.panels.state(Panel::ToneCurve),
            PanelState::Off,
            "mask Point Curve preset must never turn on global ToneCurve panel"
        );
        assert_eq!(
            r.masks[0].curves.master,
            crate::presets::curves::BuiltinCurve::MediumContrast.curve()
        );
        assert_eq!(
            r.masks[0].curves.refine_saturation, 0.75,
            "mask Point Curve preset must preserve local refine_saturation"
        );
        assert_eq!(
            r.curve_saturation, 1.0,
            "global curve_saturation must stay untouched"
        );
    }

    // Switching to Red channel disables Refine Saturation and shows the inline reason.
    h.get_by_label("Red").click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Applies to the RGB curve.").is_some(),
        "disabled Refine Saturation must explain why in the window"
    );

    // Selecting "Linear" from Point Curve when Curve auto-expanded keeps Curve open.
    h.get_by_label("RGB").click();
    h.run_steps(4);
    h.state_mut()
        .as_mut()
        .unwrap()
        .core
        .document
        .edit
        .setup_mut()
        .masks[0]
        .curves
        .refine_saturation = 1.0;
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Point Curve")
        .click();
    h.run_steps(4);
    h.get_by_label("Linear").click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Point curve").is_some(),
        "picking Linear from the mask Point Curve menu must keep Curve open"
    );
}

#[test]
fn mask_curve_single_frame_click_delete_and_escape_edge_cases() {
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use crate::model::panels::{Panel, PanelState};
    use egui_kittest::kittest::Queryable;

    let mut mask = MaskGroup {
        name: "Sky".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 0.],
            to: [0., 1.],
        })],
        ..Default::default()
    };
    mask.curves.master = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.5], [1., 1.]],
        ..Default::default()
    };
    let mut h = mask_palette_harness(vec![mask]);
    h.set_size(egui::vec2(1600., 1150.));
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 0, true);
    crate::app::develop::tools::mask_tool::MaskTool::set_group_collapsed(&h.ctx, 1, true);
    h.run_steps(4);

    // 1. Single-frame tap-to-click (press + release in one step) immediately followed
    //    by Delete on the very next frame must delete the curve point, NOT the mask.
    let rect = h.get_by_label("Point curve").rect().shrink(5.);
    let mid = rect.center();
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    {
        let e = h.state().as_ref().unwrap();
        assert_eq!(
            e.core.document.edit.recipe().masks.len(),
            1,
            "single-frame click + immediate Delete must not delete the mask"
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[0]
                .curves
                .master
                .points
                .len(),
            2,
            "single-frame click + immediate Delete must remove the curve point"
        );
    }

    // 2. Dragging Output DragValue and pressing Escape cancels the drag and keeps Masking open.
    h.state_mut()
        .as_mut()
        .unwrap()
        .core
        .document
        .edit
        .setup_mut()
        .masks[0]
        .curves
        .master = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.5], [1., 1.]],
        ..Default::default()
    };
    h.run_steps(4);
    // Select middle point so Input/Output fields are enabled.
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    let before_field = h
        .state()
        .as_ref()
        .unwrap()
        .core
        .document
        .edit
        .recipe()
        .masks[0]
        .curves
        .master
        .clone();
    let out_pos = h
        .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Output")
        .rect()
        .center();
    let out_dragged = Pos2::new(out_pos.x + 25., out_pos.y);
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(out_pos));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: out_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(out_dragged));
    h.run_steps(2);
    assert_ne!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[0]
            .curves
            .master,
        before_field,
        "dragging Output DragValue must update the curve live"
    );
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: out_dragged,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    {
        let e = h.state().as_ref().unwrap();
        assert!(
            e.view.is(crate::app::develop::state::Tool::Mask),
            "Escape mid-Output-DragValue-drag must not close Masking"
        );
        assert_eq!(
            e.core.document.edit.recipe().masks[0].curves.master,
            before_field,
            "Escape mid-Output-DragValue-drag must revert the curve"
        );
    }

    // 3. Starting with Panel::Masks == Off, dragging curve away and back to origin then pressing
    //    Escape must cancel MASK_CURVE cleanly so Panel::Masks returns to Off.
    h.state_mut()
        .as_mut()
        .unwrap()
        .core
        .document
        .edit
        .setup_mut()
        .panels
        .set(Panel::Masks, PanelState::Off);
    h.run_steps(2);
    let moved = Pos2::new(mid.x, mid.y - 30.);
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(moved));
    h.run_steps(2);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .panels
            .state(Panel::Masks),
        PanelState::On,
        "dragging mask curve turns Panel::Masks On during the drag"
    );
    // Drag back to start before pressing Escape.
    h.input_mut().events.push(egui::Event::PointerMoved(mid));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .panels
            .state(Panel::Masks),
        PanelState::Off,
        "Escape after dragging back to origin must cancel MASK_CURVE and restore Panel::Masks Off"
    );
}

#[test]
fn mask_curve_solo_mode_with_color_grading_and_hidden_panel_mid_drag() {
    use crate::app::ui::widgets::{SectionGroup, SectionSide};
    use crate::color::curve::ToneCurve;
    use crate::model::color_grading::ColorGrading;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let grad = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0., 0.],
            to: [0., 1.],
        })
    };
    let mut both = MaskGroup {
        name: "Both".into(),
        components: vec![grad()],
        adjust: LocalAdjust {
            grading: ColorGrading {
                shadows: [210. / 360., 0.6, -0.2],
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    both.curves.master = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.72], [1., 1.]],
        ..Default::default()
    };

    // --- 1. Solo Mode with BOTH Color Grading and Curve edited ---
    let mut h = mask_palette_harness(vec![both]);
    h.set_size(egui::vec2(1600., 1200.));
    for i in 0..4 {
        super::MaskTool::set_group_collapsed(&h.ctx, i, true);
    }
    h.run_steps(4);
    // Solo Mode off: both edited sections auto-expand.
    assert!(h.query_by_label("Blending").is_some());
    assert!(h.query_by_label("Point curve").is_some());

    fn mask_curve_hdr<'a>(
        h: &'a egui_kittest::Harness<'_, Option<Editor>>,
    ) -> egui_kittest::Node<'a> {
        h.query_all_by_label("Curve")
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("Masking Curve header must be visible")
    }
    fn mask_grading_hdr<'a>(
        h: &'a egui_kittest::Harness<'_, Option<Editor>>,
    ) -> egui_kittest::Node<'a> {
        h.query_all_by_label("Color Grading")
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("Masking Color Grading header must be visible")
    }

    // Right-click Curve -> Solo Mode: Curve stays open, Color Grading collapses.
    let curve_pos = mask_curve_hdr(&h).rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: curve_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: curve_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Point curve").is_some(),
        "Enabling Solo Mode from Curve must keep Curve open"
    );
    assert!(
        h.query_by_label("Blending").is_none(),
        "Enabling Solo Mode from Curve must close Color Grading"
    );

    // Click Color Grading in Solo Mode: Color Grading opens, Curve collapses.
    mask_grading_hdr(&h).click();
    h.run_steps(4);
    assert!(h.query_by_label("Blending").is_some());
    assert!(h.query_by_label("Point curve").is_none());

    // Click Curve again in Solo Mode: Curve MUST open and stay open (not snap back to Color Grading).
    mask_curve_hdr(&h).click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Point curve").is_some(),
        "Clicking edited Curve in Solo Mode must open Curve instead of snapping back to Color Grading"
    );
    assert!(h.query_by_label("Blending").is_none());

    // Switch back to Color Grading, then turn Solo Mode OFF: Curve must auto-expand again
    // (Solo Mode must not have polluted `collapsed`).
    mask_grading_hdr(&h).click();
    h.run_steps(4);
    assert!(h.query_by_label("Point curve").is_none());
    let grading_pos = mask_grading_hdr(&h).rect().center();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: grading_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: grading_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    h.get_by_label("Solo Mode").click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Point curve").is_some(),
        "Turning Solo Mode off must restore edited Curve's auto-open default"
    );

    // --- 2. Hiding the panel mid-curve-canvas-drag must not stick dragging_slider true ---
    let mut h_drag = egui_kittest::Harness::builder()
        .with_size(egui::vec2(340., 900.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, state: &mut (Option<Editor>, bool)| {
                let (slot, show_panel) = state;
                let e = slot.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    let mut mask = MaskGroup {
                        name: "Mask 1".into(),
                        components: vec![grad()],
                        ..Default::default()
                    };
                    mask.curves.master = ToneCurve {
                        points: vec![[0., 0.], [0.5, 0.5], [1., 1.]],
                        ..Default::default()
                    };
                    e.core.document.edit.setup_mut().masks = vec![mask];
                    e.select_mask(Some(0), Some(0));
                    e
                });
                if *show_panel {
                    let _peek = crate::app::ui::widgets::PeekScope::allow(ui);
                    let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                    e.mask_panel(ui);
                    e.reconcile_view();
                }
            },
            (None, true),
        );
    for i in 0..4 {
        super::MaskTool::set_group_collapsed(&h_drag.ctx, i, true);
    }
    h_drag.run_steps(3);
    let curve_rect = h_drag.get_by_label("Point curve").rect();
    let mid = curve_rect.center();
    let moved = mid + egui::vec2(0., -30.);
    h_drag
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(mid));
    h_drag.input_mut().events.push(egui::Event::PointerButton {
        pos: mid,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h_drag.run_steps(2);
    h_drag
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(moved));
    h_drag.run_steps(2);
    assert!(
        h_drag
            .state()
            .0
            .as_ref()
            .unwrap()
            .view
            .masking
            .dragging_slider(),
        "dragging mask curve point must suppress overlay"
    );

    // Hide panel while pointer is held, release pointer while hidden, then show panel again.
    h_drag.state_mut().1 = false;
    h_drag.run_steps(2);
    h_drag.input_mut().events.push(egui::Event::PointerButton {
        pos: moved,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h_drag.run_steps(2);
    h_drag.state_mut().1 = true;
    h_drag.run_steps(3);
    assert!(
        !h_drag
            .state()
            .0
            .as_ref()
            .unwrap()
            .view
            .masking
            .dragging_slider(),
        "reopening mask panel after releasing curve drag while hidden must clear dragging_slider"
    );
}

/// A RAW photo in Masking with a brush over it, its first mask selected.
fn lit_editor(ctx: &egui::Context) -> Editor {
    let metadata = Metadata {
        width: 400,
        height: 400,
        wb: [2., 1., 1.5],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ],
        ..Default::default()
    };
    // Something neutral under a light warmer than the photo's.
    let pixels = vec![[0.3, 0.2, 0.08]; 160000];
    let mut editor = masking_on(
        ctx,
        pixels,
        metadata.clone(),
        vec![gradient_a(), brush_mask("B")],
    );
    *editor.core.document.edit.setup_mut() = {
        let mut r = crate::model::recipe::Recipe::for_metadata(&metadata);
        r.temperature = 6500.;
        r.update_wb(&metadata);
        r.masks = vec![gradient_a(), brush_mask("B")];
        r
    };
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![]);
    editor
}

fn click_photo(editor: &mut Editor, at: Pos2) {
    photo_frame(
        editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    photo_frame(editor, vec![primary(at, false)]);
    photo_frame(editor, vec![]);
}

/// A click with a mask's White Balance selector gives that mask the light the photo's own
/// selector would give the photo, in one History step, and leaves Masking open.
#[test]
fn a_masks_white_balance_selector_sets_its_light_and_keeps_masking_open() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut editor = lit_editor(&ctx);
    let before = editor.core.document.edit.recipe().clone();
    let id = editor.core.document.edit.mask_id(0).unwrap();
    editor.toggle_light_pick(id);
    assert!(editor.view.picks_color());
    assert_eq!(editor.overlay(), crate::app::worker::Overlay::None);
    // On A's pin, which a click or drag would otherwise take.
    click_photo(&mut editor, Pos2::new(100., 100.));

    let im = editor.core.document.full().cloned().unwrap();
    let mut photo = before.clone();
    let gains = crate::develop::neutral_pick(&im, &before, 0.5, 0.5);
    photo.pick_white_balance(gains, &im.metadata);
    let recipe = editor.core.document.edit.recipe().clone();
    let light = recipe.masks[0].adjust.white_balance.expect("a light");
    assert_eq!(
        [light.temperature, light.tint],
        [photo.temperature, photo.tint]
    );
    assert!(light.temperature < before.temperature - 500., "{light:?}");
    let mut expected = before.clone();
    expected.masks[0].set_light(light);
    assert_eq!(recipe, expected, "nothing else moved");
    assert!(editor.view.is(Tool::Mask), "Masking stays open");
    assert_eq!(editor.selected_mask(), Some(0));
    assert!(!editor.view.picks_color(), "one click puts it away");
    editor.undo();
    assert_eq!(*editor.core.document.edit.recipe(), before, "one step");
}

/// Drags with the selector out move and paint nothing.
#[test]
fn a_masks_white_balance_selector_keeps_drags_off_its_shapes() {
    let ctx = egui::Context::default();
    let mut editor = lit_editor(&ctx);
    for m in [0, 1] {
        editor.select_mask(Some(m), Some(0));
        let before = editor.core.document.edit.recipe().clone();
        let id = editor.core.document.edit.mask_id(m).unwrap();
        editor.toggle_light_pick(id);
        assert!(!editor.mask_brush_shown());
        let at = Pos2::new(100., 100.);
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        drag_on_from(&mut editor, at);
        assert_eq!(*editor.core.document.edit.recipe(), before);
    }
}

/// A press made to pick a mask's light does nothing once the selector is put away while it
/// is held: its release paints no dab and, with Masking left, picks the photo no white
/// balance.
#[test]
fn a_press_held_as_the_light_selector_is_put_away_does_nothing() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let puts_away: [fn(&mut Editor); 3] = [
        |e| {
            let escape = egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            photo_frame(e, vec![escape]);
        },
        |e| e.select_mask(Some(1), Some(0)),
        |e| e.view.toggle(Tool::WhiteBalance),
    ];
    for (n, put_away) in puts_away.into_iter().enumerate() {
        let mut editor = lit_editor(&ctx);
        editor.select_mask(Some(1), Some(0));
        let id = editor.core.document.edit.mask_id(1).unwrap();
        editor.toggle_light_pick(id);
        let before = editor.core.document.edit.recipe().clone();
        let at = Pos2::new(60., 140.);
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        put_away(&mut editor);
        assert_eq!(editor.view.masking.light_pick(), None, "{n}");
        photo_frame(&mut editor, vec![primary(at, false)]);
        photo_frame(&mut editor, vec![]);
        assert_eq!(*editor.core.document.edit.recipe(), before, "{n}");
    }
}

/// Escape, another mask, a new shape, leaving Masking and the mask's own deletion each put
/// the selector away; Escape leaves Masking open.
#[test]
fn a_masks_white_balance_selector_is_put_away() {
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::mask_tool::Kind;
    let ctx = egui::Context::default();
    let out = || {
        let mut editor = lit_editor(&ctx);
        let id = editor.core.document.edit.mask_id(0).unwrap();
        editor.toggle_light_pick(id);
        assert_eq!(editor.light_pick_mask(), Some(0));
        editor
    };
    let mut editor = out();
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    photo_frame(&mut editor, vec![escape]);
    assert!(!editor.view.picks_color());
    assert!(editor.view.is(Tool::Mask), "Escape keeps Masking open");

    type Act = fn(&mut Editor);
    let acts: [(&str, Act); 5] = [
        ("another mask", |e| e.select_mask(Some(1), None)),
        ("a new shape", |e| e.create_mask(Kind::Linear, None)),
        ("deleted", |e| {
            e.delete_mask_direct(0);
            e.settle_mask_selection();
        }),
        ("another tool", |e| e.view.toggle(Tool::WhiteBalance)),
        ("toggled", |e| {
            let id = e.core.document.edit.mask_id(0).unwrap();
            e.toggle_light_pick(id);
        }),
    ];
    for (why, act) in acts {
        let mut editor = out();
        act(&mut editor);
        assert_eq!(editor.view.masking.light_pick(), None, "{why}");
    }
}

/// The White Balance menu switches a mask to kelvin and back, Temp showing in kelvin
/// meanwhile, and the group's Reset takes the light away.
#[test]
fn the_white_balance_menu_switches_a_mask_to_kelvin_and_back() {
    use egui_kittest::kittest::Queryable;
    let mut mask = gradient_a();
    mask.adjust.temperature = -0.4;
    let mut h = mask_palette_harness(vec![mask]);
    h.set_size(egui::vec2(1600., 1150.));
    {
        let e = h.state_mut().as_mut().unwrap();
        e.core.document.metadata = Some(Metadata::default());
        let r = e.core.document.edit.setup_mut();
        r.temperature = 5000.;
        r.tint = 0.;
    }
    super::MaskTool::set_group_collapsed(&h.ctx, 0, true);
    h.run_steps(4);
    let adjust = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        h.state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .masks[0]
            .adjust
    };
    let choose = |h: &mut egui_kittest::Harness<'_, Option<Editor>>, name: &str| {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Mask white balance")
            .click();
        h.run_steps(4);
        h.get_by_label(name).click();
        h.run_steps(4);
    };
    choose(&mut h, "Kelvin");
    let light = adjust(&h).white_balance.expect("a light");
    // 200 mired, 20 more for Temp −40.
    assert!((light.temperature - 1e6 / 220.).abs() < 1., "{light:?}");
    assert_eq!(adjust(&h).temperature, 0.);
    choose(&mut h, "Relative");
    assert_eq!(adjust(&h).white_balance, None);
    assert!((adjust(&h).temperature + 0.4).abs() < 1e-3);
    choose(&mut h, "Kelvin");
    assert!(adjust(&h).white_balance.is_some());
    h.get_by_label("Reset Color").click();
    h.run_steps(4);
    assert!(adjust(&h).is_neutral());

    // Neither a JPEG nor a monochrome RAW shows the row.
    for metadata in [
        Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        },
        Metadata {
            monochrome: true,
            ..Default::default()
        },
    ] {
        h.state_mut().as_mut().unwrap().core.document.metadata = Some(metadata);
        h.run_steps(4);
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Mask white balance")
                .is_none()
        );
    }
}

/// An editor as [`lit_editor`]'s, with the first mask's Point Color section open.
fn swatch_editor(ctx: &egui::Context) -> Editor {
    let mut editor = lit_editor(ctx);
    editor.view.masking.point_color_shown = true;
    editor
}

/// Shows Presets, Looks and History where Masking's drawer is, or puts them away again.
fn toggle_presets(editor: &mut Editor) {
    use crate::app::shell::panels::{PanelChange, WorkspacePanel};
    assert!(editor.change_panels(PanelChange::Toggle(WorkspacePanel::Presets)));
}

/// The dropper goes with its section: with Presets in the drawer's place, or in black &
/// white, it is put away, and it isn't out again once the section is back.
#[test]
fn a_masks_point_color_dropper_goes_with_its_section() {
    let ctx = egui::Context::default();
    type Act = fn(&mut Editor);
    let acts: [(&str, Act, Act); 2] = [
        ("Presets", toggle_presets, toggle_presets),
        (
            "black & white",
            |e| e.core.document.edit.setup_mut().effects.monochrome = true,
            |e| e.core.document.edit.setup_mut().effects.monochrome = false,
        ),
    ];
    for (why, hide, show) in acts {
        let mut editor = swatch_editor(&ctx);
        let id = editor.core.document.edit.mask_id(0).unwrap();
        editor.toggle_mask_point_color_pick(id);
        editor.reconcile_view();
        assert_eq!(editor.point_color_pick_mask(), Some(0), "{why}");
        hide(&mut editor);
        editor.reconcile_view();
        assert!(!editor.view.picks_color(), "{why}");
        show(&mut editor);
        editor.reconcile_view();
        assert_eq!(editor.point_color_pick_mask(), None, "{why}");
    }
}

fn finish_sample(editor: &mut Editor, ctx: &egui::Context) {
    let start = std::time::Instant::now();
    while editor.core.document.point_color_pick.is_running() {
        assert!(start.elapsed().as_secs() < 60, "sampling did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.events(ctx);
    }
}

/// A mask's Point Color dropper adds a swatch of the clicked color to that mask, in one
/// History step, selects it and leaves Masking open; the photo's own list stays as it was.
#[test]
fn a_masks_point_color_dropper_adds_a_swatch_to_the_mask() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut editor = swatch_editor(&ctx);
    let before = editor.core.document.edit.recipe().clone();
    let id = editor.core.document.edit.mask_id(0).unwrap();
    editor.toggle_mask_point_color_pick(id);
    assert!(editor.view.picks_color());
    assert!(!editor.mask_brush_shown());
    assert_eq!(editor.view.loupe_prompt(), "Pick a color to adjust");
    assert_eq!(editor.overlay(), crate::app::worker::Overlay::None);
    // The click waits for the preview to show what it samples, as the photo's does.
    editor.preview.samples_recipe = Some(editor.effective_recipe());
    editor.preview.task.invalidate();
    let at = Pos2::new(100., 100.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    editor.preview.samples_recipe = Some(editor.effective_recipe());
    editor.preview.task.invalidate();
    photo_frame(&mut editor, vec![primary(at, false)]);
    finish_sample(&mut editor, &ctx);

    let recipe = editor.core.document.edit.recipe().clone();
    assert_eq!(recipe.masks[0].point_colors.len(), 1);
    let mut expected = before.clone();
    expected.masks[0].point_colors = recipe.masks[0].point_colors.clone();
    assert_eq!(recipe, expected, "nothing else moved");
    assert_eq!(editor.view.masking.point_color_view.selected, Some(0));
    assert!(editor.view.is(Tool::Mask), "Masking stays open");
    assert!(!editor.view.picks_color(), "one click puts it away");
    let (steps, applied) = editor.core.document.edit.history().steps();
    let step = &steps[applied - 1];
    assert!(step.name.ends_with(": Point Color"), "{}", step.name);
    assert_eq!(step.value, "Add Swatch");
    editor.undo();
    assert_eq!(*editor.core.document.edit.recipe(), before, "one step");
}

/// A sample still being taken is dropped with the dropper: put away, taken up for another
/// mask, or with Masking or Develop left.
#[test]
fn a_masks_point_color_sample_is_dropped_with_its_dropper() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    type Act = fn(&mut Editor);
    let acts: [(&str, Act); 8] = [
        ("Presets", toggle_presets),
        ("black & white", |e| {
            e.core.document.edit.setup_mut().effects.monochrome = true
        }),
        ("toggled", |e| {
            let id = e.core.document.edit.mask_id(0).unwrap();
            e.toggle_mask_point_color_pick(id);
        }),
        ("another mask", |e| e.select_mask(Some(1), None)),
        ("deleted", |e| {
            e.delete_mask_direct(0);
            e.settle_mask_selection();
        }),
        ("the photo's dropper", |e| e.view.toggle(Tool::PointColor)),
        ("the Library", |e| {
            e.core.module = crate::app::Module::Library
        }),
        ("Before", |e| {
            e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly
        }),
    ];
    for (why, act) in acts {
        let mut editor = swatch_editor(&ctx);
        let id = editor.core.document.edit.mask_id(0).unwrap();
        editor.toggle_mask_point_color_pick(id);
        let sampled = editor.core.document.edit.recipe().clone();
        editor.start_point_color_sample(0.5, 0.5);
        assert!(editor.core.document.point_color_pick.is_running(), "{why}");
        act(&mut editor);
        let left = editor.core.document.edit.recipe().clone();
        editor.events(&ctx);
        assert!(!editor.core.document.point_color_pick.is_running(), "{why}");
        // Nor does one that had already arrived land anywhere.
        editor.point_color_sample_ready(Some(id), &sampled, Ok([2., 0.6, 0.3]));
        assert_eq!(*editor.core.document.edit.recipe(), left, "{why}");
    }
    // Taken up for the other mask at once, the first mask's sample is not the second's.
    let mut editor = swatch_editor(&ctx);
    let [a, b] = [0, 1].map(|m| editor.core.document.edit.mask_id(m).unwrap());
    editor.toggle_mask_point_color_pick(b);
    let sampled = editor.core.document.edit.recipe().clone();
    editor.point_color_sample_ready(Some(a), &sampled, Ok([2., 0.6, 0.3]));
    assert_eq!(*editor.core.document.edit.recipe(), sampled);
}

/// Visualize Range on a mask's swatch renders that swatch's range, without the mask's
/// overlay, and only while the mask's Point Color section shows it.
#[test]
fn a_masks_visualize_range_shows_with_its_section() {
    use crate::model::point_color::{PointColor, SwatchView};
    let ctx = egui::Context::default();
    let mut editor = swatch_editor(&ctx);
    editor.core.document.edit.setup_mut().masks[0].point_colors =
        vec![PointColor::sampled([2., 0.6, 0.3])];
    editor.view.masking.point_color_view.selected = Some(0);
    assert_eq!(editor.visualized_range(), None);
    editor.view.masking.point_color_view.visualize = true;
    assert_eq!(editor.visualized_range(), Some((Some(0), 0)));
    assert_eq!(editor.overlay(), crate::app::worker::Overlay::None);
    editor.schedule();
    let pending = editor.preview.pending.recipe.as_ref().unwrap();
    assert_eq!(
        pending.masks[0].point_colors[0].view,
        SwatchView::VisualizeRange
    );
    assert!(!editor.core.document.edit.recipe().visualizes_range());

    type Act = fn(&mut Editor);
    let acts: [(&str, Act, Act); 6] = [
        ("Presets", toggle_presets, toggle_presets),
        (
            "folded",
            |e| e.view.masking.point_color_shown = false,
            |e| e.view.masking.point_color_shown = true,
        ),
        (
            "hidden",
            |e| e.core.document.edit.setup_mut().masks[0].hidden = true,
            |e| e.core.document.edit.setup_mut().masks[0].hidden = false,
        ),
        (
            "black & white",
            |e| e.core.document.edit.setup_mut().effects.monochrome = true,
            |e| e.core.document.edit.setup_mut().effects.monochrome = false,
        ),
        (
            "Before",
            |e| e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly,
            |e| e.view.compare = crate::app::develop::before_after::Compare::Off,
        ),
        (
            "an eyedropper",
            |e| {
                let id = e.core.document.edit.mask_id(0).unwrap();
                e.toggle_light_pick(id);
            },
            |e| {
                let id = e.core.document.edit.mask_id(0).unwrap();
                e.toggle_light_pick(id);
            },
        ),
    ];
    for (why, hide, show) in acts {
        hide(&mut editor);
        assert_eq!(editor.visualized_range(), None, "{why}");
        show(&mut editor);
        assert_eq!(editor.visualized_range(), Some((Some(0), 0)), "{why}");
    }
    // Another mask starts with none of its swatches selected.
    editor.select_mask(Some(1), None);
    assert_eq!(editor.visualized_range(), None);
}
