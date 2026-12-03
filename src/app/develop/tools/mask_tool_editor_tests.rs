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
    });
    editor.document.set_image(image);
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
                let frame = editor.begin_edit_frame();
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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
    let steps = editor.document.edit.history().steps().0.len();
    assert!(
        editor.view.masking.overlay,
        "new editors show masks by default"
    );
    assert!(matches!(editor.overlay(), Overlay::Mask { index: 0, .. }));
    let points = |editor: &Editor| match &editor.document.edit.recipe().masks[0].components[0].shape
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
    assert_eq!(editor.document.edit.history().steps().0.len(), steps);
    frame(&mut editor, vec![button(b, false)]);
    assert_eq!(points(&editor), vec![painted]);
    assert_eq!(editor.document.edit.history().steps().0.len(), steps + 1);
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
    assert!(!editor.view.masking.overlay, "painting must preserve O off");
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
        editor.view.masking.brush = brush;
        editor.view.masking.overlay = overlay;
        let count = points(&editor).len();
        let (a, b) = (Pos2::new(40., 60.), Pos2::new(160., 60.));
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(a), button(a, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
        assert_eq!(points(&editor).len(), count + 1);
        assert_eq!(editor.view.masking.overlay, overlay);
        assert_eq!(matches!(editor.overlay(), Overlay::Mask { .. }), overlay);
        frame(&mut editor, vec![button(b, false)]);
        assert_eq!(editor.view.masking.overlay, overlay);
        let MaskShape::Brush { strokes } =
            &editor.document.edit.recipe().masks[0].components[0].shape
        else {
            unreachable!()
        };
        assert_eq!(strokes.last().unwrap().erase, brush == 2);
    }
    editor.document.edit.recipe().validate().unwrap();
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
    });
    editor.document.set_image(image);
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
                let frame = editor.begin_edit_frame();
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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
    in_edit_frame(&ctx, &mut editor, |e| {
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        let mut radial = MaskComponent::new(MaskShape::Radial {
            center: [0.7, 0.7],
            radii: [0.1, 0.1],
            angle: 0.,
            feather: 0.5,
        });
        radial.op = crate::model::masks::MaskOp::Add;
        e.document.edit.recipe_mut().masks.push(MaskGroup {
            components: vec![
                MaskComponent::new(MaskShape::Brush {
                    strokes: vec![stroke],
                }),
                radial,
            ],
            ..Default::default()
        });
    });
    frame(&mut editor, vec![]);
    let steps = editor.document.edit.history().steps().0.len();
    // Over the pin, the mask's overlay shows though Show Overlay is off; it goes when
    // the pointer leaves.
    editor.view.masking.overlay = false;
    assert!(!editor.view.masking.overlay);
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
    let m = &editor.document.edit.recipe().masks[0];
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
    assert_eq!(editor.document.edit.history().steps().0.len(), steps + 1);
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
    let MaskShape::Brush { strokes } = &editor.document.edit.recipe().masks[0].components[0].shape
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
    let base = editor.document.edit.recipe().masks[0].clone();
    for interruption in 0..5 {
        // The mask with its pin at `pin`, and a second like it, which a Delete moves
        // into its place.
        in_edit_frame(&ctx, &mut editor, |e| {
            let mut other = base.clone();
            other.name = "Other".into();
            e.document.edit.recipe_mut().masks = vec![base.clone(), other];
            e.select_mask(None, None);
        });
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
                in_edit_frame(&ctx, &mut editor, |e| {
                    e.document.edit.recipe_mut().masks.remove(0);
                    e.select_mask(None, None);
                });
            }
            // K starts another mask.
            _ => in_edit_frame(&ctx, &mut editor, |e| {
                e.create_mask(crate::app::develop::tools::mask_tool::Kind::Brush, None)
            }),
        }
        let before = editor.document.edit.recipe().masks.clone();
        frame(&mut editor, vec![egui::Event::PointerMoved(d)]);
        frame(&mut editor, vec![button(d, false)]);
        assert_eq!(
            editor.document.edit.recipe().masks,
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
    });
    editor.document.set_image(image);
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
                let frame = editor.begin_edit_frame();
                if editor.view.is(crate::app::develop::state::Tool::Mask) {
                    editor.mask_keys(ui.ctx())
                }
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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
    let masks = editor.document.edit.recipe().masks.clone();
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
        editor.document.edit.recipe().masks[0].components[0].shape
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
        editor.document.edit.recipe().masks[1].components[0].shape,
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
    let MaskShape::Brush { strokes } = &editor.document.edit.recipe().masks[2].components[0].shape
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
    assert_eq!(editor.document.edit.recipe().masks[2].components.len(), 2);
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
    assert_eq!(editor.document.edit.recipe().masks.len(), 2);
    editor.document.edit.recipe().validate().unwrap();
    // The whole editor draws the Masking and Remove drawers without disturbing edits.
    editor.select_mask(Some(0), Some(0));
    let saved = editor.document.edit.recipe().clone();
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
    assert_eq!(*editor.document.edit.recipe(), saved);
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
    editor.document.edit.setup_mut().hdr.enabled = true;
    editor.document.edit.setup_mut().hdr.sdr.brightness = 0.5;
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
    editor.view.masking.overlay = false;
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
    editor.document.edit.setup_mut().hdr.enabled = true;
    let rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(100.));
    let at = Pos2::new(50., 50.);
    let plain = editor.developed_lab(at, rect).unwrap();
    editor.document.edit.setup_mut().hdr.sdr.brightness = 0.8;
    assert_eq!(editor.developed_lab(at, rect).unwrap(), plain);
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
    });
    editor.document.set_image(image);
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
                let frame = editor.begin_edit_frame();
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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
        editor.document.edit.recipe().masks[0].components[0].shape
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
    editor.document.edit.recipe().validate().unwrap();
    // Dragging the off-frame centre pin moves the radial gradient further out.
    drag(
        &mut editor,
        &mut frame,
        Pos2::new(50., 200.),
        Pos2::new(30., 180.),
    );
    let MaskShape::Radial { center, .. } =
        editor.document.edit.recipe().masks[0].components[0].shape
    else {
        panic!();
    };
    assert!(
        (center[0] - (-0.35)).abs() < 0.02 && (center[1] - 0.4).abs() < 0.02,
        "{center:?}"
    );
    editor.document.edit.recipe().validate().unwrap();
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
    editor.document.edit.recipe().validate().unwrap();
    // Clicking the backdrop while Color Range is armed keeps it armed rather
    // than cancelling it without creating a mask.
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor.create_mask(crate::app::develop::tools::mask_tool::Kind::Color, None)
    });
    let masks_before = editor.document.edit.recipe().masks.len();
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
    assert_eq!(editor.document.edit.recipe().masks.len(), masks_before);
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
    editor.document.edit.recipe().validate().unwrap();
    // A valid radial mask whose radius handle lies beyond ±4 (center at [0.5, 3],
    // vertical radius 2 -> handle at [0.5, 5]) keeps its radius when that handle
    // is dragged slightly instead of jumping to 1.
    let radial_idx = editor.document.edit.recipe().masks.len();
    in_edit_frame(&ctx, &mut editor, |editor| {
        editor
            .document
            .edit
            .recipe_mut()
            .masks
            .push(crate::model::masks::MaskGroup {
                components: vec![crate::model::masks::MaskComponent::new(MaskShape::Radial {
                    center: [0.5, 3.0],
                    radii: [0.3, 2.0],
                    angle: 0.,
                    feather: 0.5,
                })],
                ..Default::default()
            });
        editor.select_mask(Some(radial_idx), Some(0));
    });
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
        editor.document.edit.recipe().masks[radial_idx].components[0].shape
    else {
        panic!("expected radial gradient");
    };
    assert!(
        (radii[1] - 2.5).abs() < 0.05,
        "dragging a radial handle past ±4 must not shrink it: {radii:?}"
    );
    editor.document.edit.recipe().validate().unwrap();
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
                    e.module = crate::app::Module::Develop;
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
                    });
                    e.document.set_image(image);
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
                    e.document.edit.setup_mut().masks.push(MaskGroup {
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
        .with_size(Vec2::new(320., 600.))
        // Each queued event is a step: a click takes 0.15 s, and the frames run
        // between single clicks keep them from counting as double-clicks.
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    for _ in 0..2 {
                        e.document.edit.setup_mut().masks.push(MaskGroup {
                            components: vec![MaskComponent::new(MaskShape::Brush {
                                strokes: Vec::new(),
                            })],
                            ..Default::default()
                        });
                    }
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e
                });
                let frame = editor.begin_edit_frame();
                editor.mask_panel(ui);
                editor.finish_edit_frame(frame, ui.ctx());
            },
            None,
        );
    harness.run_steps(10);
    let selected = |h: &egui_kittest::Harness<'_, Option<Editor>>| {
        let e = h.state().as_ref().unwrap();
        (e.selected_mask(), e.selected_component().map(|(_, c)| c))
    };
    assert_eq!(selected(&harness), (None, None), "Masking opens with none");

    harness.get_by_label("Mask 1").click();
    harness.run_steps(10);
    assert_eq!(selected(&harness), (Some(0), Some(0)));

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
        e.document.edit.recipe().masks[0].id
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
    editor.document.set_image(Arc::new(CameraImage {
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
                let frame = editor.begin_edit_frame();
                if editor.view.is(crate::app::develop::state::Tool::Mask) {
                    editor.mask_keys(ui.ctx())
                }
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks = vec![mask("A"), mask("B"), mask("C")]
    });
    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    frame(&mut editor, vec![]);

    let restored = editor.document.edit.recipe().masks.clone();
    assert_eq!(restored, [mask("A"), mask("B"), mask("C")]);

    // Make a mask, Subtract a gradient from it, then undo its making.
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Brush, None));
    assert_eq!(editor.document.edit.recipe().masks.len(), 4);
    assert_eq!(editor.selected_mask(), Some(3));
    subtract_linear(&mut editor);
    editor.undo();
    assert_eq!(editor.document.edit.recipe().masks, restored);
    drag(&mut editor, Pos2::new(100., 40.), Pos2::new(100., 160.));
    assert_eq!(
        editor.document.edit.recipe().masks,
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
    editor.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 400,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
    }));
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    in_edit_frame(ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks = masks
    });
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
            let frame = editor.begin_edit_frame();
            if editor.view.is(crate::app::develop::state::Tool::Mask) {
                editor.mask_keys(ui.ctx())
            }
            editor.viewport_ui(ui);
            editor.finish_edit_frame(frame, &ctx);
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
    // Control: with none selected, a drag from there moves A.
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    drag_on_from(&mut editor, pin);
    assert_ne!(editor.document.edit.recipe().masks[0], a, "control");
    editor.undo();
    assert_eq!(editor.document.edit.recipe().masks[0], a);

    // A new mask, then Subtract ▸ Linear on it.
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Brush, None));
    assert_eq!(editor.document.edit.recipe().masks.len(), 4);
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
    let restored = editor.document.edit.recipe().masks.clone();
    assert_eq!(restored, [a, brush_mask("B"), brush_mask("C")]);
    drag_on_from(&mut editor, pin);
    assert_eq!(editor.selected_mask(), None, "deselected");
    assert_eq!(
        editor.document.edit.recipe().masks,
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
            let frame = editor.begin_develop_frame();
            editor.develop_shortcuts(ui.ctx());
            editor.viewport_ui(ui);
            editor.finish_edit_frame(frame, &ctx);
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
    assert_eq!(editor.document.edit.recipe().masks[0], a);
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
    let restored = editor.document.edit.recipe().masks.clone();
    assert_eq!(
        restored,
        [a.clone(), brush_mask("B"), brush_mask("C")],
        "undone"
    );
    let steps = editor.document.edit.history().steps().0.len();
    drag_on_from(&mut editor, pin);
    assert_eq!(
        editor.document.edit.recipe().masks,
        restored,
        "A is left as it was"
    );
    assert_eq!(editor.document.edit.history().steps().0.len(), steps);
    // The next press is the user's own: a drag from the pin moves A.
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    drag_on_from(&mut editor, pin);
    assert_ne!(
        editor.document.edit.recipe().masks[0],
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
    let restored = editor.document.edit.recipe().masks.clone();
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
        editor.document.edit.recipe().masks,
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
    assert_eq!(editor.document.edit.recipe().masks.len(), 2, "B deleted");
    drag_on_from(&mut editor, PIN);
    assert_eq!(
        editor.document.edit.recipe().masks[0],
        gradient_a(),
        "A is left as it was"
    );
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
        editor.document.edit.recipe().masks[0],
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
    let restored = editor.document.edit.recipe().masks.clone();
    assert_eq!(
        restored,
        [gradient_a(), brush_mask("B"), brush_mask("C")],
        "undone"
    );
    photo_frame(&mut editor, vec![primary(away, false)]);
    photo_frame(&mut editor, vec![]);
    assert!(!editor.view.zoom.on, "not zoomed");
    assert_eq!(editor.document.edit.recipe().masks, restored);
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
        editor.document.edit.recipe().masks[0],
        gradient_a(),
        "undone"
    );
    photo_frame(&mut editor, vec![primary(PIN, false), primary(PIN, true)]);
    drag_on_from(&mut editor, PIN);
    assert_ne!(
        editor.document.edit.recipe().masks[0],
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
        editor.document.edit.recipe().masks[0],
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
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
    );
    drag_on_from(&mut editor, PIN);
    assert!(!editor.view.zoom.on, "not zoomed");
    assert_ne!(
        editor.document.edit.recipe().masks[0],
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
        editor.document.edit.recipe().masks,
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
    let masks = &editor.document.edit.recipe().masks;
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
            editor.document.edit.recipe().masks[0],
            gradient_a(),
            "{what}: A is left as it was"
        );
        // The next press is the user's own.
        photo_frame(
            &mut editor,
            vec![egui::Event::PointerMoved(PIN), primary(PIN, true)],
        );
        drag_on_from(&mut editor, PIN);
        assert_ne!(
            editor.document.edit.recipe().masks[0],
            gradient_a(),
            "{what}: a new press drags A"
        );
    }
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
    let restored = editor.document.edit.recipe().masks.clone();
    assert_eq!(restored[0], gradient_a(), "undone");
    photo_frame(&mut editor, vec![button(PIN, right, true)]);
    drag_on_from(&mut editor, PIN);
    photo_frame(
        &mut editor,
        vec![button(PIN + Vec2::new(0., 40.), right, false)],
    );
    assert_eq!(
        editor.document.edit.recipe().masks,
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
    assert_eq!(editor.document.edit.recipe().masks, [brush_mask("A")]);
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
        let before = editor.document.edit.recipe().clone();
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
        assert_eq!(*editor.document.edit.recipe(), before, "{key:?}: no edit");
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
        let masks = editor.document.edit.recipe().masks.clone();
        let end = at + Vec2::new(0., 40.);
        photo_frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
        photo_frame(&mut editor, vec![primary(end, false)]);
        assert_eq!(editor.document.edit.recipe().masks, masks, "{next:?}");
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
    let left = editor.document.edit.recipe().masks.clone();
    assert_eq!(left, [gradient_a(), brush_mask("C")]);
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Linear, None));
    let end = at + Vec2::new(0., 40.);
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
    photo_frame(&mut editor, vec![primary(end, false)]);
    assert_eq!(editor.document.edit.recipe().masks, left);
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
            let frame = editor.begin_edit_frame();
            if editor.view.is(crate::app::develop::state::Tool::Mask) {
                editor.mask_keys(ui.ctx())
            }
            editor.viewport_ui(ui);
            editor.finish_edit_frame(frame, &ctx);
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
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks[1].adjust.exposure = 1.
    });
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
    let masks = &editor.document.edit.recipe().masks;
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
        editor.document.edit.recipe().masks[1],
        brush_mask("B"),
        "painted"
    );
    editor.undo();
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.document.edit.recipe().masks[1], brush_mask("B"));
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
    let edited = editor.document.edit.recipe().masks[1].clone();
    back(&mut editor);
    photo_frame(&mut editor, vec![]);
    assert_ne!(editor.document.edit.recipe().masks[1], edited, "taken back");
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
    assert_eq!(e.document.edit.recipe().masks[1], brush_mask("B"));
}

#[test]
fn undoing_a_removed_component_keeps_its_mask_selected() {
    let e = b_stays_selected_through(
        b_with_a_range(),
        |e| {
            e.document.edit.recipe_mut().masks[1].components.remove(1);
        },
        undo_key_frame,
    );
    assert_eq!(e.document.edit.recipe().masks[1], b_with_a_range());
}

#[test]
fn undoing_a_rename_keeps_its_mask_selected() {
    let e = b_stays_selected_through(
        brush_mask("B"),
        |e| e.document.edit.recipe_mut().masks[1].name = "Sky".into(),
        undo_key_frame,
    );
    assert_eq!(mask_names(&e), ["A", "B"]);
}

#[test]
fn redoing_an_added_component_keeps_its_mask_selected() {
    let ctx = egui::Context::default();
    let mut e = b_stays_selected_through(brush_mask("B"), subtract_a_range, undo_key_frame);
    in_edit_frame(&ctx, &mut e, |e| e.redo());
    photo_frame(&mut e, vec![]);
    assert_eq!(e.document.edit.recipe().masks[1], b_with_a_range());
    assert_eq!(e.selected_mask(), Some(1), "B stays selected");
}

#[test]
fn a_history_click_back_one_step_keeps_the_mask_selected() {
    b_stays_selected_through(brush_mask("B"), subtract_a_range, |e| {
        let (steps, applied) = e.document.edit.history().steps();
        let at = steps[applied - 2].at();
        assert!(e.document.edit.jump(at));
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
            subtract_a_range(e);
            e.document.edit.recipe_mut().masks[1].name = "Sky".into();
        },
        undo_key_frame,
    );
    assert_eq!(e.document.edit.recipe().masks[1], brush_mask("B"));
}

/// A History click back over a rename of B and, in a later step, a
/// component added to it: B stays selected.
#[test]
fn a_history_click_back_over_a_rename_and_a_new_component_keeps_the_mask_selected() {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("A"), brush_mask("B")]);
    editor.select_mask(Some(1), Some(0));
    let start = editor.document.edit.history().steps().1;
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks[1].name = "Sky".into()
    });
    in_edit_frame(&ctx, &mut editor, subtract_a_range);
    assert_eq!(editor.document.edit.history().steps().1, start + 2);
    let at = editor.document.edit.history().steps().0[start - 1].at();
    assert!(editor.document.edit.jump(at));
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.document.edit.recipe().masks[1], brush_mask("B"));
    assert_eq!(editor.selected_mask(), Some(1), "B stays selected");
}

/// Two masks just alike, made from the same button and not yet painted,
/// with `selected` selected and a slider of the first moved, then Cmd+Z.
fn equal_masks_slider_undone(selected: usize) -> Editor {
    let ctx = egui::Context::default();
    let mut editor = masking_on_photo(&ctx, vec![brush_mask("M"), brush_mask("M")]);
    editor.select_mask(Some(selected), Some(0));
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks[0].adjust.exposure = 1.
    });
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(
        editor.document.edit.recipe().masks,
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
    assert_eq!(editor.document.edit.recipe().masks[0].adjust.exposure, 1.);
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
    let mut preset = editor.document.edit.recipe().clone();
    preset.masks = vec![unnamed(0.3), unnamed(0.7)];
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.replace_as_step(preset, None);
    });
    photo_frame(&mut editor, vec![]);
    assert_eq!(editor.selected_mask(), None);
}

fn mask_names(editor: &Editor) -> Vec<String> {
    let masks = &editor.document.edit.recipe().masks;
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
    let masks = &editor.document.edit.recipe().masks;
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
    let masks = &editor.document.edit.recipe().masks;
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
    let mut preset = editor.document.edit.recipe().clone();
    preset.masks = vec![gradient_a(), gradient_a()];
    preset.masks[1].name = "D".into();
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.replace_as_step(preset, None);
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
    in_edit_frame(&ctx, &mut editor, |e| {
        e.document.edit.recipe_mut().masks[0].adjust.exposure = 1.
    });
    shortcut_frame(&mut editor, undo_keys());
    assert_eq!(editor.document.edit.recipe().masks[0], brush_mask("A"));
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
    match &editor.document.edit.recipe().masks[m].components[0].shape {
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
    let steps = editor.document.edit.history().steps().0.len();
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
    assert_eq!(editor.document.edit.history().steps().0.len(), steps + 1);
    assert!(editor.document.edit.recipe().checked().is_ok());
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
    let range = |editor: &Editor| match editor.document.edit.recipe().masks[0].components[0].shape {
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
    assert!(editor.document.edit.recipe().checked().is_ok());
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
    assert_eq!(editor.document.edit.recipe().masks.len(), 1);
    editor.select_mask(Some(0), Some(0));
    photo_frame(&mut editor, vec![egui::Event::PointerMoved(b)]);
    photo_frame(&mut editor, vec![primary(b, false)]);
    photo_frame(&mut editor, vec![]);
    assert_eq!(
        editor.document.edit.recipe().masks[0].components[0].shape,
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
    let steps = editor.document.edit.history().steps().0.len();
    drag_box(
        &mut editor,
        Pos2::new(60., 60.),
        Pos2::new(120., 120.),
        egui::Modifiers::SHIFT,
    );
    assert_eq!(color_samples(&editor, 0), full);
    assert_eq!(editor.document.edit.history().steps().0.len(), steps);
    assert!(
        editor.messages.line().contains("five"),
        "{}",
        editor.messages.line()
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
    assert_eq!(editor.document.edit.recipe().masks.len(), 1);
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
    assert!(editor.document.edit.recipe().masks.is_empty());
    assert!(editor.view.masking.box_source.is_none());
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
    };
    let source = AiSource::recover(denoised, rawmakase_cancel::Cancel::NEVER).unwrap();
    let plain = std::sync::Arc::downgrade(editor.document.full().unwrap());
    editor.ai_denoise_update(crate::ai_denoise::Update {
        plain,
        state: crate::ai_denoise::State::Ready(source),
    });
    editor.document.edit.setup_mut().ai_denoise.enabled = true;
    editor.document.edit.setup_mut().ai_denoise.amount = 1.;
    in_edit_frame(&ctx, &mut editor, |e| e.create_mask(Kind::Color, None));
    let (a, b) = (Pos2::new(60., 60.), Pos2::new(120., 120.));
    drag_box(&mut editor, a, b, egui::Modifiers::NONE);
    let ai_lab = color_samples(&editor, 0)[0].colors()[0];
    assert!(
        ai_lab[1] < -0.05 && ai_lab[2] > 0.,
        "expected green from AI Denoise source, got {ai_lab:?}"
    );

    editor.document.edit.setup_mut().ai_denoise.enabled = false;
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
    } = editor.document.edit.recipe().masks[0].components[0].shape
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
        e.module = crate::app::Module::Develop;
        e.document.set_image(Arc::new(CameraImage {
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
        }));
        e.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([300, 200], egui::Color32::from_rgb(75, 92, 110)),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        e.document.edit.setup_mut().masks.push(MaskGroup {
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
        e.document.edit.recipe().masks[0].components[0]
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

/// Another mask's pin lying on the selected linear gradient's line is that
/// mask's to drag: the line takes only what no pin is under.
#[test]
fn another_masks_pin_on_a_gradients_line_moves_that_mask() {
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
    // R's pin at (50, 150), on L's no-effect line.
    let pin = Pos2::new(50., 150.);
    photo_frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pin), primary(pin, true)],
    );
    drag_on_from(&mut editor, pin);
    let masks = &editor.document.edit.recipe().masks;
    assert_eq!(masks[0].components[0].shape, linear, "L stays");
    assert_ne!(masks[1].components[0].shape, radial, "R moves");
}

/// Moving an unselected linear gradient mask by its pin keeps the Move cursor
/// even when a fast drag places the pointer on the gradient's middle line.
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
    // Unselected, so dragging the pin enters Drag::Move.
    editor.select_mask(None, None);
    let run = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                let frame = editor.begin_edit_frame();
                editor.viewport_ui(ui);
                editor.finish_edit_frame(frame, &ctx);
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

/// A harness drawing the Masking drawer over an editor with `masks`, Masking
/// open and nothing selected.
fn drawer_harness(
    masks: Vec<crate::model::masks::MaskGroup>,
) -> egui_kittest::Harness<'static, Option<Editor>> {
    let mut masks = Some(masks);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::Vec2::new(360., 1400.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                    e.document.edit.setup_mut().masks = masks.take().unwrap_or_default();
                    e.view.set_tool(crate::app::develop::state::Tool::Mask);
                    e
                });
                let frame = editor.begin_develop_frame();
                // Before the drawer, as the workspace runs them.
                editor.develop_shortcuts(ui.ctx());
                editor.mask_panel(ui);
                editor.finish_edit_frame(frame, ui.ctx());
            },
            None,
        );
    harness.run_steps(4);
    harness
}

/// Clicks the widgets named `labels` in turn, a few frames apart.
fn click_through(harness: &mut egui_kittest::Harness<'static, Option<Editor>>, labels: &[&str]) {
    use egui_kittest::kittest::Queryable;
    for label in labels {
        harness.get_by_label(label).click();
        harness.run_steps(4);
    }
}

fn masks_of(
    harness: &egui_kittest::Harness<'static, Option<Editor>>,
) -> Vec<crate::model::masks::MaskGroup> {
    harness
        .state()
        .as_ref()
        .unwrap()
        .document
        .edit
        .recipe()
        .masks
        .clone()
}

fn radial() -> crate::model::masks::MaskShape {
    crate::model::masks::MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.3, 0.2],
        angle: 0.,
        feather: 0.5,
    }
}

fn named(
    name: &str,
    components: Vec<crate::model::masks::MaskComponent>,
) -> crate::model::masks::MaskGroup {
    crate::model::masks::MaskGroup {
        name: name.into(),
        components,
        ..Default::default()
    }
}

/// A mask's Rename, Duplicate, Invert and Delete are in the menu on its
/// row's "…", each one step of History as the buttons they replace were.
#[test]
fn a_masks_menu_renames_duplicates_inverts_and_deletes_it() {
    use crate::model::masks::MaskComponent;
    let mut harness = drawer_harness(vec![
        named("Sky", vec![MaskComponent::new(radial())]),
        named("Face", vec![MaskComponent::new(radial())]),
    ]);
    click_through(&mut harness, &["Sky mask actions", "Invert"]);
    assert!(masks_of(&harness)[0].invert);
    assert!(!masks_of(&harness)[1].invert);
    assert!(harness.state_mut().as_mut().unwrap().document.edit.undo());
    harness.run_steps(4);
    assert!(!masks_of(&harness)[0].invert, "Invert is a step of its own");

    click_through(&mut harness, &["Face mask actions", "Duplicate"]);
    let names: Vec<_> = masks_of(&harness).into_iter().map(|m| m.name).collect();
    assert_eq!(names, ["Sky", "Face", "Face copy"]);
    assert_eq!(harness.state().as_ref().unwrap().selected_mask(), Some(2));

    click_through(&mut harness, &["Sky mask actions", "Rename"]);
    let e = harness.state_mut().as_mut().unwrap();
    assert_eq!(e.selected_mask(), Some(0), "the mask renamed is selected");
    let renamed = e.view.masking.renaming.as_ref().map(|r| r.mask);
    assert_eq!(renamed, e.document.edit.mask_id(0));
    harness.key_press(egui::Key::Escape);
    harness.run_steps(4);
    assert!(!harness.state().as_ref().unwrap().view.masking.is_renaming());

    click_through(&mut harness, &["Face copy mask actions", "Delete"]);
    let names: Vec<_> = masks_of(&harness).into_iter().map(|m| m.name).collect();
    assert_eq!(names, ["Sky", "Face"]);
    assert!(harness.state_mut().as_mut().unwrap().document.edit.undo());
    assert_eq!(masks_of(&harness).len(), 3, "Delete is undone in one step");
}

/// A component's Invert and Remove are in the menu on its row's "…";
/// removing a mask's last component deletes the mask, as Remove did.
#[test]
fn a_components_menu_inverts_and_removes_it() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    let mut harness = drawer_harness(vec![named(
        "Vignette",
        vec![
            MaskComponent::new(radial()),
            MaskComponent {
                op: MaskOp::Subtract,
                ..MaskComponent::new(MaskShape::Brush {
                    strokes: Vec::new(),
                })
            },
        ],
    )]);
    click_through(
        &mut harness,
        &["Vignette", "Brush component actions", "Invert"],
    );
    let mask = &masks_of(&harness)[0];
    assert!(mask.components[1].invert && !mask.components[0].invert);
    assert!(!mask.invert, "the component is inverted, not the mask");

    click_through(&mut harness, &["Brush component actions", "Remove"]);
    assert_eq!(masks_of(&harness)[0].components.len(), 1);
    assert_eq!(
        harness.state().as_ref().unwrap().selected_component(),
        Some((0, 0))
    );

    click_through(
        &mut harness,
        &["Radial Gradient component actions", "Remove"],
    );
    assert!(
        masks_of(&harness).is_empty(),
        "the mask goes with its last part"
    );
}

/// The selected component's settings open right under its row, above the
/// mask's other components and the masks after it, and the mask's
/// adjustments come after the whole list.
#[test]
fn the_selected_components_settings_open_under_its_row() {
    use crate::model::masks::{MaskComponent, MaskOp, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut harness = drawer_harness(vec![
        named(
            "Vignette",
            vec![
                MaskComponent::new(radial()),
                MaskComponent {
                    op: MaskOp::Intersect,
                    ..MaskComponent::new(MaskShape::Linear {
                        from: [0.5, 0.],
                        to: [0.5, 0.5],
                    })
                },
            ],
        ),
        named("Face", vec![MaskComponent::new(radial())]),
    ]);
    click_through(&mut harness, &["Vignette"]);
    let top = |h: &egui_kittest::Harness<'static, Option<Editor>>, label: &str| {
        h.get_by_label(label).rect()
    };
    let row = top(&harness, "Radial Gradient");
    let feather = top(&harness, "Feather");
    let next = top(&harness, "∩ Linear Gradient");
    let face = top(&harness, "Face");
    let amount = top(&harness, "Amount");
    assert!(row.bottom() <= feather.top(), "{row:?} {feather:?}");
    assert!(feather.bottom() <= next.top(), "{feather:?} {next:?}");
    assert!(face.bottom() <= amount.top(), "{face:?} {amount:?}");
}

use super::{Kind, kind_of};

/// What the New Brush, Linear, Radial, Color Range and Luminance Range
/// buttons did: the kind of each mask's components, what waits for the
/// photo, and the History steps taken.
type Made = (
    Vec<Vec<Kind>>,
    Option<(Kind, Option<crate::model::masks::MaskOp>)>,
    usize,
);

fn made(harness: &egui_kittest::Harness<'static, Option<Editor>>) -> Made {
    let e = harness.state().as_ref().unwrap();
    let kinds = e
        .document
        .edit
        .recipe()
        .masks
        .iter()
        .map(|m| m.components.iter().map(kind_of).collect())
        .collect();
    (
        kinds,
        e.view.masking.pending.map(|p| (p.kind, p.op)),
        e.document.edit.history().steps().1,
    )
}

/// Once the photo has a mask, the five Create tools are in the New row,
/// and each makes what it made in the Create row: the same mask, or the
/// same tool waiting for the photo, and as many History steps.
#[test]
fn the_new_rows_tools_make_what_the_create_rows_made() {
    use crate::model::masks::MaskComponent;
    for (kind, name, _) in Kind::ALL {
        let label = format!("New {name} mask");
        let mut first = drawer_harness(Vec::new());
        let before = made(&first);
        click_through(&mut first, &[&label]);
        let (kinds, pending, steps) = made(&first);
        let mut later = drawer_harness(vec![named("Sky", vec![MaskComponent::new(radial())])]);
        let (kinds_before, _, steps_before) = made(&later);
        click_through(&mut later, &[&label]);
        let (later_kinds, later_pending, later_steps) = made(&later);
        assert_eq!(later_pending, pending, "{name}");
        assert_eq!(later_steps - steps_before, steps - before.2, "{name}");
        assert_eq!(
            later_kinds[..1],
            kinds_before[..],
            "{name}: the mask before stays"
        );
        assert_eq!(later_kinds[1..], kinds[..], "{name}");
        assert!(
            kind != Kind::Brush || !kinds.is_empty(),
            "a brush mask is made at once"
        );
    }
}

/// With as many masks as a photo holds, a mask's menu says so under its
/// disabled Duplicate, as the button's tooltip did.
#[test]
fn a_full_photos_duplicate_says_why_it_is_disabled() {
    use crate::model::masks::{MAX_GROUPS, MaskComponent, MasksFull};
    use egui_kittest::kittest::{NodeT, Queryable};
    let masks: Vec<_> = (0..MAX_GROUPS)
        .map(|i| named(&format!("M{i}"), vec![MaskComponent::new(radial())]))
        .collect();
    let mut harness = drawer_harness(masks.clone());
    click_through(&mut harness, &["M0 mask actions"]);
    assert!(
        harness
            .get_by_label("Duplicate")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label(&MasksFull.message());
    assert_eq!(masks_of(&harness), masks);
}

/// A right-click, and Control-click on macOS, opens a row's menu and changes
/// nothing else: neither which mask nor which component is selected.
#[test]
fn a_context_click_opens_a_rows_menu_and_keeps_the_selection() {
    use crate::model::masks::MaskComponent;
    use egui_kittest::kittest::Queryable;
    let mut harness = drawer_harness(vec![named(
        "Vignette",
        vec![
            MaskComponent::new(radial()),
            MaskComponent::new(crate::model::masks::MaskShape::Brush {
                strokes: Vec::new(),
            }),
        ],
    )]);
    click_through(&mut harness, &["Vignette"]);
    let selected = |h: &egui_kittest::Harness<'static, Option<Editor>>| {
        h.state().as_ref().unwrap().selected_component()
    };
    assert_eq!(selected(&harness), Some((0, 0)));
    for (row, item) in [("Brush", "Remove"), ("Vignette", "Duplicate")] {
        for control in [false, true] {
            if control && !cfg!(target_os = "macos") {
                continue;
            }
            let node = harness.get_by_label(row);
            if control {
                node.click_modifiers(egui::Modifiers::CTRL);
            } else {
                node.click_secondary();
            }
            harness.run_steps(4);
            harness.get_by_label(item);
            assert_eq!(selected(&harness), Some((0, 0)), "{row}, {control}");
            harness.key_press(egui::Key::Escape);
            harness.run_steps(4);
            assert!(harness.query_by_label(item).is_none(), "{row}, {control}");
        }
    }
}

/// A menu's Invert, Duplicate, Delete and Remove are named in History as the
/// edits they are.
#[test]
fn the_menus_steps_are_named_in_history() {
    use crate::model::masks::MaskComponent;
    let mut harness = drawer_harness(vec![named("Sky", vec![MaskComponent::new(radial())])]);
    for (clicks, name) in [
        (["Sky mask actions", "Invert"], "Sky"),
        (["Sky mask actions", "Duplicate"], "Radial Gradient Mask"),
        (
            ["Radial Gradient component actions", "Remove"],
            "Delete Mask",
        ),
        (["Sky mask actions", "Delete"], "Delete Mask"),
    ] {
        click_through(&mut harness, &clicks);
        let (steps, at) = harness
            .state()
            .as_ref()
            .unwrap()
            .document
            .edit
            .history()
            .steps();
        assert_eq!(steps[at - 1].step().name, name, "{clicks:?}");
    }
}

/// With a row's menu open, the keys are the menu's: Escape closes it and not
/// Masking, and Delete deletes no mask, above all not the selected one when
/// the menu is another's.
#[test]
fn an_open_row_menu_keeps_masking_and_its_masks_from_the_keys() {
    use crate::model::masks::MaskComponent;
    use egui_kittest::kittest::Queryable;
    let masks: Vec<_> = ["A", "B", "C"]
        .map(|name| named(name, vec![MaskComponent::new(radial())]))
        .into();
    let mut harness = drawer_harness(masks.clone());
    click_through(&mut harness, &["A", "B mask actions"]);
    harness.get_by_label("Duplicate");
    harness.key_press(egui::Key::Delete);
    harness.run_steps(4);
    assert_eq!(masks_of(&harness), masks, "Delete left the masks");
    if harness.query_by_label("Duplicate").is_none() {
        click_through(&mut harness, &["B mask actions"]);
    }
    harness.key_press(egui::Key::Escape);
    harness.run_steps(4);
    assert!(harness.query_by_label("Duplicate").is_none(), "closed");
    let e = harness.state().as_ref().unwrap();
    assert!(e.view.is(crate::app::develop::state::Tool::Mask));
    assert_eq!(e.selected_mask(), Some(0));
    // Closed, Delete is the selected mask's again.
    harness.key_press(egui::Key::Delete);
    harness.run_steps(4);
    assert_eq!(masks_of(&harness), masks[1..]);
}

/// Duplicating the mask before the selected one puts the copy where the
/// selected one was: a gradient waiting for that one's Subtract is dropped,
/// not drawn on the copy.
#[test]
fn duplicating_the_mask_before_the_selected_one_drops_its_waiting_shape() {
    use crate::model::masks::{MaskComponent, MaskOp};
    let mut harness = drawer_harness(vec![
        named("A", vec![MaskComponent::new(radial())]),
        named("B", vec![MaskComponent::new(radial())]),
    ]);
    click_through(&mut harness, &["B"]);
    let ctx = harness.ctx.clone();
    let e = harness.state_mut().as_mut().unwrap();
    in_edit_frame(&ctx, e, |e| {
        e.create_mask(Kind::Linear, Some(MaskOp::Subtract))
    });
    assert!(e.waiting_shape().is_some());
    e.view.masking.overlay = true;
    e.view.masking.adjusted();
    click_through(&mut harness, &["A mask actions", "Duplicate"]);
    let e = harness.state().as_ref().unwrap();
    assert_eq!(mask_names(e), ["A", "A copy", "B"]);
    assert_eq!(e.selected_mask(), Some(1));
    assert!(
        e.waiting_shape().is_none(),
        "B's gradient is not the copy's"
    );
    assert!(e.view.masking.overlay, "the copy's overlay shows");
}

/// Removing a component that isn't selected keeps the selected one selected,
/// wherever it is then; removing the selected one selects the first.
#[test]
fn removing_another_component_keeps_the_selected_one() {
    use crate::model::masks::{MaskComponent, MaskShape};
    for (selected, removed, then) in [
        ("Brush", "Radial Gradient", 0),
        ("Brush", "Linear Gradient", 1),
        ("Linear Gradient", "Radial Gradient", 1),
        ("Linear Gradient", "Linear Gradient", 0),
    ] {
        let mut harness = drawer_harness(vec![named(
            "M",
            vec![
                MaskComponent::new(radial()),
                MaskComponent::new(MaskShape::Brush {
                    strokes: Vec::new(),
                }),
                MaskComponent::new(MaskShape::Linear {
                    from: [0.5, 0.],
                    to: [0.5, 0.5],
                }),
            ],
        )]);
        let actions = format!("{removed} component actions");
        click_through(&mut harness, &["M", selected, &actions, "Remove"]);
        assert_eq!(
            harness.state().as_ref().unwrap().selected_component(),
            Some((0, then)),
            "{selected} selected, {removed} removed"
        );
    }
}

/// An inverted mask and component say so in their rows' names and in their
/// menus' Invert, for assistive technology.
#[test]
fn an_inverted_row_says_so_to_assistive_technology() {
    use crate::model::masks::MaskComponent;
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut harness = drawer_harness(vec![named("Sky", vec![MaskComponent::new(radial())])]);
    click_through(&mut harness, &["Sky"]);
    for (row, actions) in [
        ("Sky", "Sky mask actions"),
        ("Radial Gradient", "Radial Gradient component actions"),
    ] {
        click_through(&mut harness, &[actions, "Invert"]);
        harness.get_by_label(&format!("{row}, inverted"));
        click_through(&mut harness, &[actions]);
        assert_eq!(
            harness.get_by_label("Invert").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True),
            "{row}"
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(4);
    }
}

/// Deleting a mask that isn't selected, from its menu, leaves the selected
/// one selected, wherever it is then.
#[test]
fn deleting_another_mask_keeps_the_selected_one() {
    use crate::model::masks::MaskComponent;
    for (deleted, then) in [("A", Some(0)), ("C", Some(1)), ("B", None)] {
        let mut harness = drawer_harness(
            ["A", "B", "C"]
                .map(|name| named(name, vec![MaskComponent::new(radial())]))
                .into(),
        );
        let actions = format!("{deleted} mask actions");
        click_through(&mut harness, &["B", &actions, "Delete"]);
        let e = harness.state().as_ref().unwrap();
        assert_eq!(masks_of(&harness).len(), 2, "{deleted}");
        assert_eq!(e.selected_mask(), then, "{deleted}");
    }
}

/// Renaming from its menu keeps the selected mask's selected component, with
/// its settings and its brush; another mask is selected at its first one.
#[test]
fn renaming_the_selected_mask_from_its_menu_keeps_its_component() {
    use crate::model::masks::{MaskComponent, MaskShape};
    let components = || {
        vec![
            MaskComponent::new(radial()),
            MaskComponent::new(MaskShape::Brush {
                strokes: Vec::new(),
            }),
        ]
    };
    for (renamed, then) in [("A", (0, 1)), ("B", (1, 0))] {
        let mut harness = drawer_harness(vec![named("A", components()), named("B", components())]);
        let actions = format!("{renamed} mask actions");
        click_through(&mut harness, &["A", "Brush", &actions, "Rename"]);
        let e = harness.state().as_ref().unwrap();
        assert!(e.view.masking.renaming.is_some(), "{renamed}");
        assert_eq!(e.selected_component(), Some(then), "{renamed}");
    }
}

/// A row chosen with the keyboard keeps it, though the settings that were
/// open above it close: Tab goes on from there.
#[test]
fn a_row_chosen_with_the_keyboard_keeps_it() {
    use crate::model::masks::{MaskComponent, MaskShape};
    use egui_kittest::kittest::{NodeT, Queryable};
    let components = || {
        vec![
            MaskComponent::new(radial()),
            MaskComponent::new(MaskShape::Brush {
                strokes: Vec::new(),
            }),
        ]
    };
    for (row, then) in [("Brush", (0, 1)), ("B", (1, 0))] {
        let mut harness = drawer_harness(vec![named("A", components()), named("B", components())]);
        click_through(&mut harness, &["A"]);
        harness.get_by_label(row).focus();
        harness.run_steps(4);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        let e = harness.state().as_ref().unwrap();
        assert_eq!(e.selected_component(), Some(then), "{row}");
        assert!(
            harness.get_by_label(row).accesskit_node().is_focused(),
            "{row}"
        );
    }
}

/// An open row menu stays its own mask's where an Undo moves it, and closes
/// when the Undo takes the mask away: it never becomes another mask's.
#[test]
fn an_undo_leaves_an_open_row_menu_with_its_mask() {
    use crate::model::masks::MaskComponent;
    use egui_kittest::kittest::Queryable;
    let masks = || {
        ["A", "B"]
            .map(|name| named(name, vec![MaskComponent::new(radial())]))
            .to_vec()
    };
    let undo = |harness: &mut egui_kittest::Harness<'static, Option<Editor>>| {
        assert!(harness.state_mut().as_mut().unwrap().document.edit.undo());
        harness.run_steps(4);
    };
    for right_click in [false, true] {
        let open = |harness: &mut egui_kittest::Harness<'static, Option<Editor>>, name: &str| {
            if right_click {
                harness.get_by_label(name).click_secondary();
            } else {
                let more = format!("{name} mask actions");
                harness.get_by_label(&more).click();
            }
            harness.run_steps(4);
        };
        // A comes back before B, whose menu is open.
        let mut harness = drawer_harness(masks());
        click_through(&mut harness, &["A mask actions", "Delete"]);
        open(&mut harness, "B");
        undo(&mut harness);
        click_through(&mut harness, &["Invert"]);
        let inverted: Vec<_> = masks_of(&harness).iter().map(|m| m.invert).collect();
        assert_eq!(inverted, [false, true], "{right_click}");
        // The copy goes, and its menu with it.
        let mut harness = drawer_harness(masks());
        click_through(&mut harness, &["A mask actions", "Duplicate"]);
        open(&mut harness, "A copy");
        harness.get_by_label("Duplicate");
        undo(&mut harness);
        assert!(
            harness.query_by_label("Duplicate").is_none(),
            "{right_click}"
        );
        assert!(!egui::Popup::is_any_open(&harness.ctx), "{right_click}");
    }
}

/// A component has no identity: its open menu closes when an Undo brings
/// another back, which could have taken its place.
#[test]
fn an_undo_never_hands_a_components_menu_to_another() {
    use crate::model::masks::{MaskComponent, MaskShape};
    use egui_kittest::kittest::Queryable;
    let mut harness = drawer_harness(vec![named(
        "M",
        vec![
            MaskComponent::new(radial()),
            MaskComponent::new(MaskShape::Brush {
                strokes: Vec::new(),
            }),
        ],
    )]);
    let remove = ["M", "Radial Gradient component actions", "Remove"];
    click_through(&mut harness, &remove);
    click_through(&mut harness, &["Brush component actions"]);
    harness.get_by_label("Remove");
    assert!(harness.state_mut().as_mut().unwrap().document.edit.undo());
    harness.run_steps(4);
    assert!(harness.query_by_label("Remove").is_none());
}
