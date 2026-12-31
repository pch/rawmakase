//! Editor tests of `viewport`: the whole editor driven through its frames.
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata};
use eframe::egui::{Pos2, Rect};
use std::sync::Arc;

#[test]
fn keyboard_fit_and_physical_pixel_region() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // Z turns the zoom on; F belongs to the chrome now (see `chrome`), so it
    // leaves the photo's zoom as it was.
    for (key, expected) in [(egui::Key::Z, true), (egui::Key::F, true)] {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| e.draw(ui));
        output.textures_delta.clear();
        assert_eq!(e.view.zoom.on, expected);
    }
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 12,
        height: 8,
        pixels: vec![[0.1; 3]; 96].into(),
        metadata: Metadata {
            width: 12,
            height: 8,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.core.document.set_image(image);
    e.view.zoom.on = true;
    e.view.viewport = Vec2::new(4., 2.);
    // The view's own region is in physical pixels; the one rendered adds a
    // margin around it.
    let view = e
        .view
        .zoom
        .region([e.view.viewport.x, e.view.viewport.y], 12, 8);
    assert_eq!(view, Some([4, 3, 4, 2]));
    assert_eq!(e.region(), Some([3, 2, 6, 4]));
}

/// Cmd+0 is 100%, Cmd+1 fits, and Cmd+= / Cmd+- zoom by a constant factor from
/// the fitted size, stopping at 100% on the way.
#[test]
fn zoom_keys_go_to_100_percent_fit_and_step_by_a_factor() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.module = Module::Develop;
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 1000,
        height: 1000,
        pixels: vec![[0.1; 3]; 1_000_000].into(),
        metadata: Metadata {
            width: 1000,
            height: 1000,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    // Fits at 0.2: 200 pixels of view for 1000 of photo.
    editor.view.viewport = Vec2::splat(200.);
    let mut press = |key, physical, modifiers| {
        ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(physical),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |_| editor.zoom_keys(&ctx),
        )
        .textures_delta
        .clear();
        (editor.view.zoom.on, editor.view.zoom.level)
    };
    let cmd = egui::Modifiers::COMMAND;
    assert_eq!(press(egui::Key::Num0, egui::Key::Num0, cmd), (true, 1.));
    assert!(!press(egui::Key::Num1, egui::Key::Num1, cmd).0);
    let (on, level) = press(egui::Key::Equals, egui::Key::Equals, cmd);
    assert!(on && (level - 0.2 * std::f32::consts::SQRT_2).abs() < 1e-4);
    // 0.28, 0.4, 0.57, 0.8, then 100% rather than 113%.
    for _ in 0..3 {
        press(egui::Key::Equals, egui::Key::Equals, cmd);
    }
    assert_eq!(press(egui::Key::Equals, egui::Key::Equals, cmd), (true, 1.));
    // Cmd+Option+0 types another character on macOS; the physical key counts.
    press(egui::Key::Num1, egui::Key::Num1, cmd);
    let alt = egui::Modifiers {
        alt: true,
        ..egui::Modifiers::COMMAND
    };
    assert_eq!(press(egui::Key::Equals, egui::Key::Num0, alt), (true, 1.));
    // Fit again from just above it.
    press(egui::Key::Num1, egui::Key::Num1, cmd);
    press(egui::Key::Equals, egui::Key::Equals, cmd);
    assert!(!press(egui::Key::Minus, egui::Key::Minus, cmd).0);
    // From Fit, Cmd+- steps below Fit down to 6.25%, and Cmd+= stops back at Fit.
    let (on, level) = press(egui::Key::Minus, egui::Key::Minus, cmd);
    assert!(on && (level - 0.2 / std::f32::consts::SQRT_2).abs() < 1e-4);
    for _ in 0..8 {
        press(egui::Key::Minus, egui::Key::Minus, cmd);
    }
    assert_eq!(
        press(egui::Key::Minus, egui::Key::Minus, cmd),
        (true, 0.0625)
    );
    // Stepping back up from 6.25% reaches Fit and stops there.
    let mut at_fit = None;
    for _ in 0..8 {
        let (on, level) = press(egui::Key::Equals, egui::Key::Equals, cmd);
        if !on {
            at_fit = Some(level);
            break;
        }
    }
    // Returning to Fit after stepping below Fit restores the prior click/Z
    // zoom-in target (here 0.2 * sqrt(2), from the Cmd+= above) rather than
    // making a below-Fit step the toggle level.
    let prior = 0.2 * std::f32::consts::SQRT_2;
    assert!(
        at_fit.is_some_and(|l| (l - prior).abs() < 1e-4),
        "Cmd+= from below Fit stops at Fit and restores prior level: {at_fit:?}"
    );
    // Starting from 100% -> Fit -> Cmd+- -> Cmd+= -> Z zooms in to 100%.
    press(egui::Key::Num0, egui::Key::Num0, cmd);
    press(egui::Key::Num1, egui::Key::Num1, cmd);
    press(egui::Key::Minus, egui::Key::Minus, cmd);
    assert_eq!(
        press(egui::Key::Equals, egui::Key::Equals, cmd),
        (false, 1.)
    );
    assert_eq!(
        press(egui::Key::Z, egui::Key::Z, egui::Modifiers::NONE),
        (true, 1.)
    );
    // Quitting while temporarily zoomed out via Cmd+- does not save the
    // transient below-Fit level either.
    press(egui::Key::Num1, egui::Key::Num1, cmd);
    let (on, level) = press(egui::Key::Minus, egui::Key::Minus, cmd);
    assert!(on && level < 0.2);
    assert_eq!(editor.view.zoom.saved_level(), 1.);
}

/// Crop stays open while zoomed out below Fit, returns to Fit if Fit shrinks
/// below the current level (cropping a cropped photo, shrinking the window,
/// or stepping to a larger photo), and closes when zoomed in past Fit.
#[test]
fn crop_stays_open_zoomed_out_and_closes_when_zoomed_in() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.module = Module::Develop;
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 1000,
        height: 1000,
        pixels: vec![[0.1; 3]; 1_000_000].into(),
        metadata: Metadata {
            width: 1000,
            height: 1000,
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
    editor.view.viewport = Vec2::splat(400.); // Fit is 0.4.
    editor.view.last_fit = Some(0.4);
    editor.view.toggle(Tool::Crop);
    assert!(editor.view.is(Tool::Crop));
    // Zooming out below Fit keeps Crop open.
    editor.step_zoom(-1);
    assert!(editor.view.zoom.on);
    assert!(editor.view.zoom.level < 0.4);
    assert!(editor.view.is(Tool::Crop));
    // Re-opening Crop while zoomed out keeps the zoomed-out view.
    editor.view.toggle(Tool::Crop);
    assert!(!editor.view.is(Tool::Crop));
    editor.view.toggle(Tool::Crop);
    assert!(editor.view.is(Tool::Crop));
    assert!(editor.view.zoom.on && editor.view.zoom.level < 0.4);
    // Shrinking the window so Fit drops below the zoomed-out level returns to
    // Fit while keeping Crop open (never leaving Crop hidden on a zoomed-in photo).
    let draw = |editor: &mut Editor, size: f32| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(size))),
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
            },
        );
        out.textures_delta.clear();
    };
    draw(&mut editor, 400.);
    assert!(editor.view.is(Tool::Crop) && editor.view.zoom.on);
    draw(&mut editor, 200.); // Uncropped Fit is now 0.2 < 0.283.
    assert!(editor.view.is(Tool::Crop), "Crop stays open");
    assert!(
        !editor.view.zoom.on,
        "viewport returns to Fit instead of hiding the crop frame"
    );
    // Opening Crop on a cropped photo zoomed below its cropped Fit (0.4) but
    // above its uncropped Fit (0.2) returns to Fit on the next frame with Crop open.
    editor.view.toggle(Tool::Crop); // Close Crop.
    editor.core.document.edit.setup_mut().crop = [0.25, 0.25, 0.75, 0.75];
    draw(&mut editor, 200.); // Cropped Fit is 200/500 = 0.4.
    editor.step_zoom(-1); // 0.4 / sqrt(2) = 0.283 (< 0.4 cropped, > 0.2 uncropped).
    assert!(editor.view.zoom.on && editor.view.zoom.level > 0.2);
    editor.view.toggle(Tool::Crop);
    draw(&mut editor, 200.);
    assert!(editor.view.is(Tool::Crop));
    assert!(!editor.view.zoom.on);
    // Zooming in past Fit closes Crop.
    editor.set_zoom(1.);
    assert!(!editor.view.is(Tool::Crop));
    // Opening Crop while zoomed in returns to Fit.
    editor.view.toggle(Tool::Crop);
    assert!(editor.view.is(Tool::Crop));
    assert!(!editor.view.zoom.on);
    // Staying zoomed out below Fit keeps Crop open across `next_document`.
    draw(&mut editor, 400.);
    editor.step_zoom(-1);
    assert!(editor.view.is(Tool::Crop) && editor.view.zoom.on);
    editor.view.next_document();
    assert!(editor.view.is(Tool::Crop) && editor.view.zoom.on);
}

#[test]
fn photo_click_zooms_and_drag_pans_without_editing() {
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
        pixels: vec![[0.1; 3]; 160000].into(),
        metadata: Metadata {
            width: 400,
            height: 400,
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
    let recipe = editor.core.document.edit.recipe().clone();
    let mut frame = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        (
            editor.view.zoom.on,
            editor.view.zoom.pan,
            editor.core.document.edit.recipe().clone(),
        )
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let p = Pos2::new(100., 100.);
    frame(vec![]);
    frame(vec![egui::Event::PointerMoved(p), button(p, true)]);
    let (zoom, original_pan, _) = frame(vec![button(p, false)]);
    assert!(zoom);
    frame(vec![button(p, true)]);
    let q = Pos2::new(140., 130.);
    let (zoom, pan, after) = frame(vec![egui::Event::PointerMoved(q)]);
    assert!(zoom);
    assert!(pan[0] < original_pan[0] && pan[1] < original_pan[1]);
    assert_eq!(recipe, after);
    let (zoom, _, _) = frame(vec![button(q, false)]);
    assert!(zoom, "Releasing a pan must not toggle zoom");
    frame(vec![button(q, true)]);
    assert!(!frame(vec![button(q, false)]).0);
}

/// Zoomed in at 1.5x scaling, a pointer step of one point is a pixel and a
/// half: the photo is drawn on whole screen pixels wherever the pan puts it, or
/// a slow drag softens it every other frame.
#[test]
fn a_zoomed_in_photo_sits_on_whole_screen_pixels() {
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(1.5);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 400,
        height: 300,
        pixels: vec![[0.2; 3]; 120_000].into(),
        metadata: Metadata {
            width: 400,
            height: 300,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    e.core.module = Module::Develop;
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([40, 30], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    e.view.zoom.on = true;
    e.view.zoom.level = 1.;
    for step in 0..12 {
        e.view.zoom.pan = [0.4 + step as f32 * 0.0137, 0.45 + step as f32 * 0.0091];
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(100., 80.))),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        )
        .textures_delta
        .clear();
        let at = e.view.shown_rect.expect("the photo is drawn").min * 1.5;
        assert!(
            (at.x - at.x.round()).abs() < 1e-3 && (at.y - at.y.round()).abs() < 1e-3,
            "drawn at {at:?} pixels"
        );
    }
}

/// In Fit, the render is the size of the view in screen pixels and is drawn one
/// texel to one screen pixel, on whole pixels. Centred in a view with an odd
/// number of pixels to spare, it would otherwise sit half a pixel off, and
/// linear filtering would average each pair of neighbouring pixels, softening
/// every Fit view.
#[test]
fn a_fitted_photo_is_drawn_texel_for_pixel_on_whole_screen_pixels() {
    for ppp in [1., 1.5] {
        // Portrait in a landscape view, as a headshot is; sizes in points.
        for screen in [[100., 81.], [101., 80.], [133., 97.], [140.5, 101.]] {
            fit_drawn_texel_for_pixel(ppp, screen, [300, 400], [300, 400], [0., 0., 1., 1.]);
        }
    }
}

/// While a half-size decode stands in for the photo, its Fit is drawn at the size
/// its render comes out at, which is sized from the decode: cropped, the decode
/// can round to another shape than the photo's own size does.
#[test]
fn a_half_size_decode_s_fit_is_drawn_texel_for_pixel() {
    for ppp in [1., 1.5] {
        fit_drawn_texel_for_pixel(
            ppp,
            [100., 100.],
            [300, 200],
            [600, 400],
            [0., 0., 0.335, 1.],
        );
    }
}

/// Draws a Fit of a photo `photo` pixels in size, decoded at `decoded` and cropped
/// to `crop`, in a view `screen` points in size at `ppp` pixels per point, given a
/// texture the size its render comes out at; and checks that it is drawn on whole
/// pixels, one texel to one pixel.
fn fit_drawn_texel_for_pixel(
    ppp: f32,
    screen: [f32; 2],
    decoded: [u32; 2],
    photo: [u32; 2],
    crop: [f32; 4],
) {
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(ppp);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let metadata = Metadata {
        width: photo[0],
        height: photo[1],
        wb: [1.; 3],
        ..Default::default()
    };
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: decoded[0],
        height: decoded[1],
        pixels: vec![[0.2; 3]; (decoded[0] * decoded[1]) as usize].into(),
        metadata: metadata.clone(),
        fast: decoded != photo,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.core.document.set_image(image.clone());
    e.core.document.metadata = Some(metadata);
    e.core.document.edit.change(None, |r| r.crop = crop);
    e.core.module = Module::Develop;
    let run = |e: &mut Editor| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen.into())),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        )
        .textures_delta
        .clear();
    };
    // These frames measure the view (a new scale takes effect a frame late).
    run(&mut e);
    run(&mut e);
    // The render's size, as a render scheduled now comes out.
    let recipe = e.effective_recipe();
    let fit = e
        .render_edges(&crate::develop::Geometry::new(&image, &recipe, 0))
        .fit;
    let (w, h) = crate::develop::quality::rendered_size(&image, &recipe, fit).unwrap();
    let size = [w as usize, h as usize];
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled(size, egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    e.view.zoom_anim = None;
    run(&mut e);
    let shown = e.view.shown_rect.expect("the photo is drawn");
    let at = shown.min * ppp;
    let drawn = shown.size() * ppp;
    assert!(
        (at.x - at.x.round()).abs() < 1e-3 && (at.y - at.y.round()).abs() < 1e-3,
        "{ppp}x in {screen:?}: drawn at {at:?} pixels"
    );
    assert!(
        (drawn.x - size[0] as f32).abs() < 1e-3 && (drawn.y - size[1] as f32).abs() < 1e-3,
        "{ppp}x in {screen:?}: a {size:?} render drawn {drawn:?} pixels"
    );
}

/// Visualize HDR's overlay is due over an HDR edit whose master renders, whatever
/// the display: on an SDR display, under Preview for SDR display and beside a
/// clipping warning too, keyed without the display's headroom; the whole photo in
/// Fit, a 100% region over it zoomed in. It isn't while it is off, HDR is off, the
/// master is refused or the camera's thumbnail shows.
#[test]
fn the_hdr_overlay_is_due_wherever_the_master_renders() {
    use crate::app::develop::before_after::Compare;
    use crate::app::develop::hdr_preview::{Key, Part};
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.core.document.edit.setup_mut().hdr.enabled = true;
    assert_eq!(e.hdr_overlay_due().unwrap_err(), "Visualize HDR is off");
    e.view.visualize_hdr = true;
    let key = |e: &crate::app::Editor, part| {
        Key::new(
            e.core.document.full().unwrap(),
            &e.effective_recipe(),
            None,
            part,
            1.,
        )
        .with_marks(crate::develop::HdrMarks {
            highlights: false,
            shadows: false,
            visualize: true,
            headroom: 1.,
        })
    };
    // An SDR display: no master shows, the overlay does.
    assert!(e.hdr_preview_due().is_err());
    let due = e
        .hdr_overlay_due()
        .expect("over an HDR edit on an SDR display");
    assert_eq!(due.key, key(&e, Part::Whole(16)));
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    assert_eq!(
        e.hdr_overlay_due().unwrap().key,
        due.key,
        "the display changes nothing"
    );
    e.view.sdr_preview = true;
    assert!(e.hdr_overlay_due().is_ok(), "Preview for SDR display");
    e.view.sdr_preview = false;
    e.view.zoom.set(1.);
    let region = e.region().expect("a 100% region");
    let due = e.hdr_overlay_due().expect("at 100%");
    assert_eq!(due.key, key(&e, Part::Region(region)));
    assert_eq!(due.under, Some(key(&e, Part::Whole(16))));
    e.view.zoom.set(0.);

    e.view.compare = Compare::CameraThumbnail;
    assert!(e.hdr_overlay_due().is_err(), "the camera's thumbnail");
    e.view.compare = Compare::Off;
    // A Sharpening slider held with Alt shows its gray view, which the
    // overlay's colors would cover.
    e.view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(
        crate::develop::sharpening::SharpeningPreview::Masking,
    ));
    assert!(e.hdr_overlay_due().is_err(), "a Sharpening view");
    e.view.alt_view = None;
    e.core.document.edit.setup_mut().effects.clarity = 0.6;
    assert!(e.hdr_overlay_due().is_err(), "refused in HDR");
    e.core.document.edit.setup_mut().effects.clarity = 0.;
    e.core.document.edit.setup_mut().hdr.enabled = false;
    assert_eq!(e.hdr_overlay_due().unwrap_err(), "HDR is off");
}

/// Where light past the display's peak still reaches it (Windows), the master is due at a
/// headroom that holds all the signal does, unless Preferences limits it to the
/// display's. What judges light, such as the clipping warning, goes on using the
/// display's, and an SDR display shows no master either way.
#[test]
fn the_master_goes_past_the_displays_peak_where_the_display_gets_it() {
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.core.document.edit.setup_mut().hdr.enabled = true;
    let headroom = |e: &crate::app::Editor| e.hdr_preview_due().unwrap().key.headroom();
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 4.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    assert_eq!(headroom(&e), 4., "held by the system");
    e.view.hdr_display.passes_peak = true;
    assert_eq!(headroom(&e), 256.);
    assert_eq!(e.view.hdr_display.shown_headroom(), 4.);
    e.view
        .clipping
        .toggle(crate::app::develop::clipping::ClipSide::Highlights);
    let job = e.hdr_job().unwrap();
    assert_eq!(job.headroom, 256.);
    assert_eq!(job.marks.unwrap().headroom, 4., "the clipping warning's");
    e.core.session.hdr_limit_to_display = true;
    assert_eq!(headroom(&e), 4.);
    e.core.session.hdr_limit_to_display = false;
    e.view.hdr_display = HdrDisplay {
        passes_peak: true,
        ..HdrDisplay::default()
    };
    assert!(e.hdr_preview_due().is_err(), "an SDR display");
}

/// The clipping warning (J) of an HDR edit whose master renders judges the master, as
/// Lightroom Classic 15.6's does while its SDR preview is off and as the threshold
/// view does: drawn over the master, which still shows, as Visualize HDR's overlay
/// is, keyed by the display's headroom for its highlights, on an SDR display too (at
/// headroom 1). The SDR rendition's render then draws no warning of its own. Preview
/// for SDR display, HDR off or a refused master bring back the SDR rendition's.
#[test]
fn the_clipping_warning_of_an_hdr_edit_judges_its_master() {
    use crate::app::develop::clipping::ClipSide;
    use crate::app::shell::display::HdrDisplay;
    use crate::develop::HdrMarks;
    use crate::rendered::ClipOverlay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    let hdr = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.view.hdr_display = hdr;
    e.core.document.edit.setup_mut().hdr.enabled = true;
    let highlights = ClipOverlay {
        highlights: true,
        shadows: false,
    };
    e.view.clipping.toggle(ClipSide::Highlights);

    assert!(e.hdr_preview_due().is_ok(), "the master still shows");
    assert_eq!(e.sdr_clipping(), ClipOverlay::NONE);
    let due = e.hdr_overlay_due().expect("J's marks over the master");
    assert_eq!(
        due.key.marks(),
        Some(HdrMarks {
            highlights: true,
            shadows: false,
            visualize: false,
            headroom: 4.,
        })
    );
    assert_eq!(due.key.headroom(), 4.);

    // Visualize HDR turns the warning off, as in Lightroom: its stop colors alone,
    // which the display changes nothing of.
    e.view.set_visualize_hdr(true);
    let due = e.hdr_overlay_due().unwrap();
    assert_eq!(
        due.key.marks(),
        Some(HdrMarks {
            highlights: false,
            shadows: false,
            visualize: true,
            headroom: 1.,
        })
    );
    assert_eq!(due.key.headroom(), 1.);
    e.view.set_visualize_hdr(false);
    e.view.clipping.toggle(ClipSide::Highlights);

    // The shadows' warning alone needs no headroom.
    e.view.clipping.toggle(ClipSide::Highlights);
    e.view.clipping.toggle(ClipSide::Shadows);
    assert_eq!(e.hdr_overlay_due().unwrap().key.headroom(), 1.);
    e.view.clipping.toggle(ClipSide::Shadows);
    e.view.clipping.toggle(ClipSide::Highlights);

    // An SDR display: the SDR rendition shows, J's marks are the master's.
    e.view.hdr_display = HdrDisplay {
        potential: 1.,
        ..hdr
    };
    assert!(e.hdr_preview_due().is_err());
    assert_eq!(e.sdr_clipping(), ClipOverlay::NONE);
    assert_eq!(e.hdr_overlay_due().unwrap().key.headroom(), 1.);
    e.view.hdr_display = hdr;

    // Beside the edit, a side shows its SDR rendition's warning: the master's marks
    // are drawn over the photo Develop renders alone, as Visualize HDR's are.
    use crate::app::develop::before_after::{Axis, Compare, Side};
    e.core.document.before = Some(e.core.document.edit.recipe().clone());
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    e.schedule_sides();
    assert!(e.hdr_preview_due().is_ok(), "the edit beside Before");
    assert_eq!(
        e.hdr_side_due(Side::Before).unwrap_err(),
        "a visualization is shown"
    );
    e.view.compare = Compare::Off;

    // Preview for SDR display, HDR off, or a master refused: the SDR rendition's J.
    e.view.sdr_preview = true;
    assert_eq!(e.sdr_clipping(), highlights);
    assert!(e.hdr_overlay_due().is_err());
    e.view.sdr_preview = false;
    e.core.document.edit.setup_mut().effects.clarity = 0.6;
    assert_eq!(e.sdr_clipping(), highlights);
    assert!(e.hdr_overlay_due().is_err());
    assert!(e.hdr_preview_due().is_err(), "drawn into the SDR rendition");
    e.core.document.edit.setup_mut().effects.clarity = 0.;
    e.core.document.edit.setup_mut().hdr.enabled = false;
    assert_eq!(e.sdr_clipping(), highlights);
    assert!(e.hdr_overlay_due().is_err());
}

/// The GPU draws the clipping warning (J) and Visualize HDR of an HDR edit into the
/// master it presents for the window: the edit's render asks for the overlay's marks,
/// judged as the overlay's key judges them, and renders again when they change. The
/// CPU's overlay is left out only where the master shown carries exactly those marks:
/// not over the SDR rendition, nor over a master with other marks or none.
#[test]
fn the_gpu_draws_an_hdr_edits_clipping_warning_into_its_master() {
    use crate::app::develop::clipping::ClipSide;
    use crate::app::develop::state::Picture;
    use crate::app::develop::state::PresentedHdr;
    use crate::app::shell::display::HdrDisplay;
    use crate::app::worker::HdrJob;
    use crate::develop::HdrMarks;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.core.document.edit.setup_mut().hdr.enabled = true;
    assert_eq!(e.hdr_job().unwrap().marks, None, "nothing to mark");
    e.view.clipping.toggle(ClipSide::Highlights);
    let marks = HdrMarks {
        highlights: true,
        shadows: false,
        visualize: false,
        headroom: 4.,
    };
    assert_eq!(
        e.hdr_job(),
        Some(HdrJob {
            headroom: 4.,
            marks: Some(marks),
        })
    );
    e.schedule();
    assert_eq!(e.preview.last_hdr, e.hdr_job(), "the render asks for them");
    let id = e.preview.task.id();
    e.follow_hdr_display();
    assert_eq!(e.preview.task.id(), id, "nothing changed");

    // A master presented with those marks: no CPU overlay over it. What is drawn is
    // what the viewport draws: the GPU's master the preview due lets through.
    use crate::app::develop::viewport::{GpuHdr, gpu_hdr_for};
    let drawn = |e: &crate::app::Editor, picture: &Option<Picture>| {
        gpu_hdr_for(picture.as_ref(), e.hdr_preview_due().ok().as_ref()).map(|h| h.job())
    };
    let whole = |e: &crate::app::Editor| GpuHdr {
        whole: drawn(e, &e.preview.texture),
        region: None,
        region_drawn: false,
        cpu_master: false,
    };
    let due = e.hdr_overlay_due().unwrap();
    let presented = |marks| {
        Some(Picture::presented_with(
            egui::TextureId::User(1),
            [16, 12],
            Some(PresentedHdr::synthetic(
                egui::TextureId::User(2),
                [16, 12],
                4.,
                marks,
            )),
        ))
    };
    e.preview.texture = presented(Some(marks));
    assert!(e.gpu_marks_shown(&due, whole(&e)));
    // One without them is still drawn while they render, with the CPU's overlay over
    // it, as is the SDR rendition alone.
    e.preview.texture = presented(None);
    assert!(whole(&e).whole.is_some(), "no flash to SDR");
    assert!(!e.gpu_marks_shown(&due, whole(&e)));
    // While the render asking for them runs, the CPU's overlay waits for them; once
    // it lands without them, the CPU draws them.
    assert!(e.preview.task.is_running());
    assert!(
        !e.cpu_overlay_needed(&due, whole(&e)),
        "the marks are coming"
    );
    e.preview.task.finish(e.preview.task.id());
    assert!(
        e.cpu_overlay_needed(&due, whole(&e)),
        "the render landed without them"
    );
    e.preview.texture = Some(Picture::presented(egui::TextureId::User(1), [16, 12]));
    assert!(!e.gpu_marks_shown(&due, whole(&e)));
    e.preview.texture = presented(Some(marks));

    // Visualize HDR, which turns J off, changes the marks: the edit renders again,
    // and until it lands the master carrying the old ones isn't drawn.
    e.view.set_visualize_hdr(true);
    let due = e.hdr_overlay_due().unwrap();
    assert_eq!(whole(&e).whole, None, "other marks");
    assert!(!e.gpu_marks_shown(&due, whole(&e)));
    e.follow_hdr_display();
    assert_ne!(e.preview.task.id(), id, "Visualize HDR toggled");
    assert_eq!(
        e.preview.last_hdr.unwrap().marks,
        Some(HdrMarks {
            highlights: false,
            shadows: false,
            visualize: true,
            headroom: 1.,
        })
    );
    e.view.set_visualize_hdr(false);
    e.view.toggle_clipping(ClipSide::Highlights);

    // J let go: a master that still carries its marks isn't shown as the master, so
    // no stale marks show; another render presents it without them.
    e.view.clipping.toggle(ClipSide::Highlights);
    assert_eq!(e.hdr_job().unwrap().marks, None);
    use crate::app::develop::hdr_preview::Presentation;
    assert_eq!(e.hdr_presentation(), Presentation::Rendering, "stale marks");
    e.preview.texture = presented(None);
    assert!(matches!(e.hdr_presentation(), Presentation::Hdr { .. }));
    e.view.clipping.toggle(ClipSide::Highlights);

    // At 100%, only a region drawn with the marks where the overlay is due stands in
    // for it: not one rendered before a pan, which leaves the area it uncovers
    // unmarked, nor one a turn holds back, which isn't drawn at all.
    use crate::app::develop::state::TextureMode;
    e.view.zoom.set(1.);
    let region = e.region().expect("a 100% region");
    let due = e.hdr_overlay_due().unwrap();
    e.preview.texture = presented(None);
    e.preview.region = presented(Some(marks));
    e.preview.mode = TextureMode::Region(region);
    let zoomed = |e: &crate::app::Editor| GpuHdr {
        whole: drawn(e, &e.preview.texture),
        region: drawn(e, &e.preview.region),
        region_drawn: true,
        cpu_master: false,
    };
    assert!(e.gpu_marks_shown(&due, zoomed(&e)), "the region due");
    let held = GpuHdr {
        region: None,
        region_drawn: false,
        ..zoomed(&e)
    };
    assert!(!e.gpu_marks_shown(&due, held), "a region a turn holds back");
    e.preview.mode = TextureMode::Region([region[0] + 1, region[1], region[2], region[3]]);
    assert!(
        !e.gpu_marks_shown(&due, zoomed(&e)),
        "a region rendered before a pan"
    );
    // Its render failed: that region, marked by the GPU, still shows where it was,
    // and its marks stand there with it; the CPU draws none over it.
    e.schedule();
    e.preview.task.finish(e.preview.task.id());
    assert!(
        !e.cpu_overlay_needed(&due, zoomed(&e)),
        "over a failed pan's region"
    );
    // Unless the CPU's master of the part due covers it.
    let covered = GpuHdr {
        cpu_master: true,
        ..zoomed(&e)
    };
    assert!(e.cpu_overlay_needed(&due, covered), "over the CPU's master");
    // A pan this frame, which asks for the region it reaches as the frame ends (a
    // minimap glide, a resized view): the GPU brings its marks, the CPU waits.
    let before = [0, 0, 1, 1];
    e.preview.mode = TextureMode::Region(before);
    e.preview.last_region = Some(before);
    assert_ne!(e.region(), Some(before));
    assert!(
        !e.cpu_overlay_needed(&due, zoomed(&e)),
        "the pan's render comes"
    );
    e.preview.last_region = e.region();

    // Where the CPU's overlay would take over, the photo under it carries no marks of
    // its own, or its clear pixels would show stale ones: while the region due isn't
    // drawn yet, a kept whole frame's marks stand, with the photo they mark. (The
    // edit's render for the marks due was asked for and has landed.)
    e.schedule();
    e.preview.task.finish(e.preview.task.id());
    e.preview.mode = TextureMode::Region(region);
    e.preview.texture = presented(Some(marks));
    let kept = GpuHdr {
        whole: drawn(&e, &e.preview.texture),
        region: None,
        region_drawn: false,
        cpu_master: false,
    };
    assert!(
        !e.cpu_overlay_needed(&due, kept),
        "over a kept frame's marks"
    );
    // Once the region lands without them (the CPU's), the CPU draws them over it.
    let fallen_back = GpuHdr {
        region_drawn: true,
        ..kept
    };
    assert!(
        e.cpu_overlay_needed(&due, fallen_back),
        "over an unmarked region"
    );
    // Under a whole frame without marks, the CPU draws them.
    e.preview.texture = presented(None);
    let plain = GpuHdr {
        whole: drawn(&e, &e.preview.texture),
        ..kept
    };
    assert!(e.cpu_overlay_needed(&due, plain));
    // A region render that failed leaves the kept frame in its mode; the CPU's master
    // of the region drawn over it hides its marks, so the CPU draws the region's.
    e.preview.texture = presented(Some(marks));
    e.preview.mode = TextureMode::Whole;
    let failed = GpuHdr {
        whole: drawn(&e, &e.preview.texture),
        ..kept
    };
    assert!(
        !e.cpu_overlay_needed(&due, failed),
        "the kept frame's marks"
    );
    let covered = GpuHdr {
        cpu_master: true,
        ..failed
    };
    assert!(e.cpu_overlay_needed(&due, covered), "over the CPU's master");
    // A region the CPU renders (grain, say) under a kept GPU frame: a render of the
    // same view doesn't wait for the GPU, which doesn't render that region.
    e.preview.mode = TextureMode::Region(region);
    e.preview.region = Some(Picture::presented(egui::TextureId::User(3), [16, 12]));
    e.schedule();
    assert!(e.preview.task.is_running());
    let cpu_region = GpuHdr {
        whole: drawn(&e, &e.preview.texture),
        region: None,
        region_drawn: true,
        cpu_master: false,
    };
    let preview = e.hdr_preview_due().unwrap();
    assert!(
        e.cpu_master_needed(&preview, None, cpu_region),
        "its master"
    );
    assert!(e.cpu_overlay_needed(&due, cpu_region), "its marks");
}

/// A toggle of J or Visualize HDR, in the frame it happens, before the edit's render
/// for it is asked for at the end of that frame: where the GPU presents the master,
/// neither the CPU's overlay nor its master is asked for meanwhile, as the render
/// brings both within a frame or two; once it lands without them, the CPU's are.
#[test]
fn a_toggle_of_hdr_marks_waits_for_the_gpus_render() {
    use crate::app::develop::clipping::ClipSide;
    use crate::app::develop::state::Picture;
    use crate::app::develop::state::PresentedHdr;
    use crate::app::develop::viewport::{GpuHdr, gpu_hdr_for};
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.core.document.edit.setup_mut().hdr.enabled = true;
    let presented = |marks| {
        Some(Picture::presented_with(
            egui::TextureId::User(1),
            [16, 12],
            Some(PresentedHdr::synthetic(
                egui::TextureId::User(2),
                [16, 12],
                4.,
                marks,
            )),
        ))
    };
    let gpu = |e: &crate::app::Editor| GpuHdr {
        whole: gpu_hdr_for(
            e.preview.texture.as_ref(),
            e.hdr_preview_due().ok().as_ref(),
        )
        .map(|h| h.job()),
        region: None,
        region_drawn: false,
        cpu_master: false,
    };
    // The GPU's master, no marks, its render landed.
    e.schedule();
    e.preview.task.finish(e.preview.task.id());
    e.preview.texture = presented(None);

    // J pressed: this frame draws before the render for it is asked for.
    e.view.clipping.toggle(ClipSide::Highlights);
    let due = e.hdr_overlay_due().unwrap();
    assert!(
        !e.cpu_overlay_needed(&due, gpu(&e)),
        "asked at the frame's end"
    );
    e.follow_hdr_display();
    assert!(!e.cpu_overlay_needed(&due, gpu(&e)), "rendering");
    e.preview.task.finish(e.preview.task.id());
    assert!(e.cpu_overlay_needed(&due, gpu(&e)), "landed without them");

    // The master shown carries J's marks; J let go: its master isn't drawn, and no
    // CPU master is asked for while the render without them comes.
    let marks = e.hdr_job().unwrap().marks;
    e.preview.texture = presented(marks);
    e.view.clipping.toggle(ClipSide::Highlights);
    let preview = e.hdr_preview_due().unwrap();
    assert_eq!(gpu(&e).whole, None, "stale marks");
    assert!(
        !e.cpu_master_needed(&preview, None, gpu(&e)),
        "asked at the frame's end"
    );
    e.follow_hdr_display();
    assert!(!e.cpu_master_needed(&preview, None, gpu(&e)), "rendering");
    e.preview.task.finish(e.preview.task.id());
    assert!(
        e.cpu_master_needed(&preview, None, gpu(&e)),
        "landed without one"
    );

    // The display's headroom moves: the master shown, held to the old one, isn't
    // drawn, and nothing is asked of the CPU while the GPU's render for the new one
    // comes.
    e.preview.texture = presented(None);
    e.schedule();
    e.preview.task.finish(e.preview.task.id());
    e.view.hdr_display.headroom = 8.;
    let preview = e.hdr_preview_due().unwrap();
    e.view.clipping.toggle(ClipSide::Highlights);
    let due = e.hdr_overlay_due().unwrap();
    assert_eq!(gpu(&e).whole, None, "held to another headroom");
    assert!(
        !e.cpu_master_needed(&preview, None, gpu(&e)),
        "the master comes"
    );
    assert!(!e.cpu_overlay_needed(&due, gpu(&e)), "the marks come");
}

/// The clipping warning (J) and Visualize HDR never show together, as in Lightroom
/// Classic 15.6: turning either on turns the other off, J's keys, its toolbar button
/// and a triangle's click alike; a hovered triangle shows its warning alone. The
/// marks an overlay or the GPU draws never hold both.
#[test]
fn the_clipping_warning_and_visualize_hdr_exclude_each_other() {
    use crate::app::develop::clipping::ClipSide;
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.core.document.edit.setup_mut().hdr.enabled = true;

    // J with Visualize HDR on: Visualize HDR goes off.
    e.view.set_visualize_hdr(true);
    e.view.toggle_clipping_both();
    assert!(e.view.clipping.both_on());
    assert!(!e.view.visualize_hdr, "J");
    // Visualize HDR with J on: J goes off.
    e.view.set_visualize_hdr(true);
    assert!(e.view.visualize_hdr);
    assert!(!e.view.clipping.overlay().any(), "Visualize HDR");
    // A triangle's click, likewise.
    e.view.toggle_clipping(ClipSide::Highlights);
    assert!(e.view.clipping.is_on(ClipSide::Highlights));
    assert!(!e.view.visualize_hdr, "a triangle's click");
    e.view.toggle_clipping(ClipSide::Highlights);
    // Hovering a triangle with Visualize HDR on shows the warning alone.
    e.view.set_visualize_hdr(true);
    e.view.clipping.set_hover(Some(ClipSide::Shadows));
    let marks = e.hdr_overlay_due().unwrap().key.marks().unwrap();
    assert!(marks.shadows && !marks.visualize, "{marks:?}");
    assert_eq!(e.hdr_job().unwrap().marks.map(|m| m.visualize), Some(false));
    e.view.clipping.set_hover(None);
    assert!(e.hdr_overlay_due().unwrap().key.marks().unwrap().visualize);
    // Under Preview for SDR display, J is drawn into the SDR rendition's frame: until
    // a frame without it lands, Visualize HDR isn't drawn over that one.
    use crate::app::develop::viewport::GpuHdr;
    e.view.set_visualize_hdr(false);
    e.view.sdr_preview = true;
    e.view.toggle_clipping_both();
    e.preview.texture = Some(crate::app::develop::state::Picture::presented(
        egui::TextureId::User(1),
        [16, 12],
    ));
    e.preview.texture_clipping = e.sdr_clipping();
    assert!(e.preview.texture_clipping.any());
    e.view.set_visualize_hdr(true);
    let due = e.hdr_overlay_due().unwrap();
    let drawn = GpuHdr {
        whole: None,
        region: None,
        region_drawn: false,
        cpu_master: false,
    };
    assert!(
        !e.cpu_overlay_needed(&due, drawn),
        "over J drawn into the frame"
    );
    e.preview.texture_clipping = crate::rendered::ClipOverlay::NONE;
    assert!(e.cpu_overlay_needed(&due, drawn), "the frame without it");
}

/// Whether the master or the SDR rendition judges the clipping warning is a view
/// change the SDR rendition renders again for, both ways, on an SDR display too,
/// where the master shows in neither: its warning is drawn into that render.
#[test]
fn a_view_change_moving_the_clipping_warning_renders_again() {
    use crate::app::develop::clipping::ClipSide;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.core.document.edit.setup_mut().hdr.enabled = true;
    e.view.clipping.toggle(ClipSide::Highlights);
    e.schedule();
    assert!(e.clipping_judges_master());
    for sdr_preview in [true, false] {
        let before = e.preview.task.id();
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| e.view.sdr_preview = sdr_preview);
        assert_eq!(e.clipping_judges_master(), !sdr_preview);
        assert_ne!(
            e.preview.task.id(),
            before,
            "Preview for SDR display {sdr_preview}"
        );
    }
    // Turning the warning off and on while the master judges it changes nothing the
    // SDR rendition draws, but a side beside the edit draws it: it renders again.
    for _ in 0..2 {
        let before = e.preview.task.id();
        crate::app::testing::in_edit_frame(&ctx, &mut e, |e| {
            e.view.clipping.toggle(ClipSide::Highlights)
        });
        assert_ne!(e.preview.task.id(), before, "J toggled");
    }
}

/// Develop is due to show an HDR edit's master on a display with headroom: the whole
/// photo in Fit and zoomed out, a 100% region over it zoomed in, of Before alone, and
/// of each side of Before/After. The SDR rendition shows where the display has none,
/// the edit is SDR or refused in HDR, the camera's thumbnail shows, or a visualization
/// is drawn into the render (but the clipping warning, which judges the master).
#[test]
fn the_hdr_master_is_due_in_every_view_of_an_hdr_edit() {
    use crate::app::develop::before_after::{Axis, Compare, Side};
    use crate::app::develop::clipping::ClipSide;
    use crate::app::develop::hdr_preview::{Key, Part, Presentation};
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    let hdr = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.view.hdr_display = hdr;
    assert_eq!(e.hdr_preview_due().unwrap_err(), "HDR is off");
    e.core.document.edit.setup_mut().hdr.enabled = true;
    let key = |e: &crate::app::Editor, part| {
        Key::new(
            e.core.document.full().unwrap(),
            &e.effective_recipe(),
            None,
            part,
            4.,
        )
    };
    let due = e.hdr_preview_due().expect("an HDR edit in Fit");
    assert_eq!(e.hdr_presentation(), Presentation::Rendering);
    assert_eq!(due.key, key(&e, Part::Whole(16)));
    assert!(due.under.is_none());

    // Zoomed out, the whole photo at the zoomed size; at 100%, the region rendered
    // over the whole photo at its Fit size.
    e.view.zoom.set(0.75);
    assert_eq!(e.hdr_preview_due().unwrap().key, key(&e, Part::Whole(24)));
    e.view.zoom.set(1.);
    let region = e.region().expect("a 100% region");
    let due = e.hdr_preview_due().expect("an HDR edit at 100%");
    assert_eq!(due.key, key(&e, Part::Region(region)));
    assert_eq!(due.under, Some(key(&e, Part::Whole(16))));
    e.view.zoom.set(0.);

    e.view.hdr_display = HdrDisplay {
        potential: 1.,
        ..hdr
    };
    assert!(e.hdr_preview_due().is_err(), "an SDR display");
    e.view.hdr_display = hdr;

    // Before alone is Before's own master, or its SDR rendition.
    let mut before = e.core.document.edit.recipe().clone();
    before.hdr.enabled = false;
    e.core.document.before = Some(before.clone());
    e.view.compare = Compare::BeforeOnly;
    assert_eq!(e.hdr_preview_due().unwrap_err(), "HDR is off");
    before.hdr.enabled = true;
    e.core.document.before = Some(before.clone());
    assert!(e.hdr_preview_due().is_ok(), "Before in HDR");

    // Beside the edit, each side is its own.
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    assert!(e.hdr_preview_due().is_ok(), "After beside Before");
    assert!(
        e.hdr_side_due(Side::Before).is_err(),
        "Before not yet asked for"
    );
    e.schedule_sides();
    let side = e
        .hdr_side_due(Side::Before)
        .expect("Before beside the edit");
    assert_eq!(side.key.part(), Part::Whole(16));
    before.hdr.enabled = false;
    e.core.document.before = Some(before);
    e.schedule_sides();
    assert_eq!(e.hdr_side_due(Side::Before).unwrap_err(), "HDR is off");
    assert!(e.hdr_preview_due().is_ok(), "After stays HDR");
    // The Basic panel names the side showing its SDR rendition, and why.
    assert_eq!(
        e.hdr_side_presentations(),
        [("Before", Presentation::Sdr("HDR is off"))]
    );
    // On an SDR display too: Before's settings have HDR off, which the note
    // says rather than the display, so a side in SDR isn't named for it.
    e.view.hdr_display = HdrDisplay {
        potential: 1.,
        ..hdr
    };
    e.schedule_sides();
    assert_eq!(
        e.hdr_side_presentations(),
        [("Before", Presentation::Sdr("HDR is off"))]
    );
    e.view.hdr_display = hdr;
    e.schedule_sides();
    e.view.compare = Compare::BeforeOnly;
    assert_eq!(e.hdr_side_presentations(), []);

    e.view.compare = Compare::CameraThumbnail;
    assert!(e.hdr_preview_due().is_err(), "the camera's thumbnail");
    e.view.compare = Compare::Off;

    // The clipping warning judges the master, drawn over it.
    e.view.clipping.toggle(ClipSide::Highlights);
    assert!(e.hdr_preview_due().is_ok(), "the clipping warning");
    e.view.clipping.toggle(ClipSide::Highlights);

    e.view.monitor = crate::app::preferences::monitor::MonitorProfile::Srgb;
    assert!(
        e.hdr_preview_due().is_err(),
        "a monitor profile of RAWmakase's own"
    );
    e.view.monitor = Default::default();

    e.core.module = Module::Library;
    assert!(e.hdr_preview_due().is_err(), "the Library's Loupe");
    e.core.module = Module::Develop;

    // AI Denoise previews in HDR, keyed by the result the SDR rendition shows: each
    // result, partial or final, renders the master again.
    e.core.document.edit.setup_mut().ai_denoise.enabled = true;
    let plain = e.hdr_preview_due().expect("AI Denoise").key;
    let image = e.core.document.full().unwrap().clone();
    let source =
        crate::develop::AiSource::recover((*image).clone(), rawmakase_cancel::Cancel::NEVER)
            .unwrap();
    e.core.document.ai.begin_test_request(&image);
    e.ai_denoise_update(crate::ai_denoise::Update {
        plain: std::sync::Arc::downgrade(&image),
        state: crate::ai_denoise::State::Partial(source),
    });
    let partial = e.hdr_preview_due().expect("a partial result").key;
    assert_ne!(partial, plain, "a result is a new render");
    assert_eq!(
        e.hdr_histogram_due().map(|(k, _)| k),
        Ok(crate::app::develop::hdr_histogram::Key::new(
            &image,
            &e.effective_recipe(),
            e.core.document.ai.source(),
        )),
        "the histogram follows the result too"
    );
    e.core.document.edit.setup_mut().ai_denoise.enabled = false;
    assert_eq!(e.hdr_preview_due().unwrap().key, key(&e, Part::Whole(16)));

    // Contrast renders in HDR; Highlights does not yet.
    e.core.document.edit.setup_mut().contrast = 20.;
    assert!(e.hdr_preview_due().is_ok(), "Contrast");
    e.core.document.edit.setup_mut().contrast = 0.;
    e.core.document.edit.setup_mut().effects.clarity = 0.6;
    assert!(e.hdr_preview_due().is_err(), "refused in HDR");
    e.core.document.edit.setup_mut().effects.clarity = 0.;
    assert!(e.hdr_preview_due().is_ok());
}

/// The HDR readout reads a 100% region where the HDR preview draws it, by its own
/// key's region, not where the SDR rendition's last region sits: the two workers
/// finish in either order, so after a pan the HDR region can land first.
#[test]
fn the_hdr_readout_reads_the_region_where_the_hdr_preview_draws_it() {
    use crate::app::develop::hdr_preview::{Part, Slot};
    use crate::app::develop::state::TextureMode;
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.core.document.edit.setup_mut().hdr.enabled = true;
    e.view.zoom.set(1.);
    let region = e.region().expect("a 100% region");
    assert_ne!(region, [0, 0, 4, 4]);
    // The SDR rendition's last region is elsewhere: it hasn't caught up with a pan.
    e.preview.mode = TextureMode::Region([0, 0, 4, 4]);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(64., 48.));
    let g =
        crate::develop::Geometry::new(e.core.document.full().unwrap(), &e.effective_recipe(), 0);
    let reads = e.hdr_preview_reads(rect);
    assert_eq!(reads.len(), 1, "the whole photo only with the region shown");
    let (slot, key, at) = &reads[0];
    assert_eq!((*slot, key.part()), (Slot::Region, Part::Region(region)));
    assert_eq!(
        *at,
        crate::app::develop::before_after::region_on(rect, [g.width, g.height], region)
    );
    // In Fit, the whole photo where the photo is.
    e.view.zoom.set(0.);
    let reads = e.hdr_preview_reads(rect);
    assert_eq!(reads.len(), 1);
    assert_eq!((reads[0].0, reads[0].2), (Slot::Whole, rect));
}

/// An HDR edit shown as its SDR rendition because of the display waits for the
/// display: a Wayland display that turns HDR on wakes no idle window, so the window
/// keeps rechecking while one is open, and only then.
#[test]
fn an_hdr_edit_refused_by_the_display_waits_for_it() {
    use crate::app::shell::display::HdrDisplay;
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.hdr_display = HdrDisplay::default();
    assert!(!e.hdr_awaits_display(), "HDR is off");
    e.core.document.edit.setup_mut().hdr.enabled = true;
    assert!(e.hdr_awaits_display(), "an HDR edit on an SDR display");
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 4.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    assert!(!e.hdr_awaits_display(), "shown in HDR");
}

/// An editor showing an HDR edit in Fit on a display with headroom 4.
fn hdr_editor(ctx: &egui::Context) -> crate::app::Editor {
    use crate::app::shell::display::HdrDisplay;
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(ctx, Default::default(), true);
    e.preview.last_fit_edge = 64;
    e.view.viewport = egui::Vec2::new(16., 12.);
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.core.document.edit.setup_mut().hdr.enabled = true;
    e
}

/// The readout falls back on the HDR histogram's master, so an HDR edit's master is
/// still measured while the histogram is hidden and the scope card draws nothing.
#[test]
fn a_hidden_histogram_still_measures_the_hdr_master_for_the_readout() {
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    e.view.histogram_shown = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while e.hdr_histogram_master().is_none() {
        assert!(std::time::Instant::now() < deadline, "never measured");
        let mut output = ctx.run_ui(Default::default(), |ui| e.scope_cards(ui, true));
        output.textures_delta.clear();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The GPU's HDR master, presented with the picture the viewport draws, shows while
/// the master is due at the headroom it was presented for, and the Basic panel says
/// so; at another headroom the CPU's renders, and the GPU's texture is kept from
/// being written while it is drawn.
#[test]
fn the_gpus_hdr_master_shows_where_it_was_presented_at_the_headroom_due() {
    use crate::app::develop::hdr_preview::Presentation;
    use crate::app::develop::state::{Picture, PresentedHdr};
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    let headroom = e.hdr_preview_due().unwrap().key.headroom();
    let hdr = PresentedHdr::synthetic(egui::TextureId::User(2), [16, 12], headroom, None);
    e.preview.texture = Some(Picture::presented_with(
        egui::TextureId::User(1),
        [16, 12],
        Some(hdr.clone()),
    ));
    assert_eq!(e.hdr_presentation(), Presentation::Hdr { stops: 2. });
    // Brighter: the display's headroom moved; until the GPU presents for it, the CPU's.
    e.view.hdr_display.headroom = 8.;
    assert_eq!(e.hdr_presentation(), Presentation::Rendering);
    e.view.hdr_display.headroom = 4.;
    // Not due (Preview for SDR display): the SDR rendition, whatever was presented.
    e.view.sdr_preview = true;
    assert!(matches!(e.hdr_presentation(), Presentation::Sdr(_)));
    e.view.sdr_preview = false;
    // An SDR picture alone: the CPU's master.
    e.preview.texture = Some(Picture::presented(egui::TextureId::User(1), [16, 12]));
    assert_eq!(e.hdr_presentation(), Presentation::Rendering);

    // Drawn by the GPU, the master asks for EDR without a CPU render.
    let g =
        crate::develop::Geometry::new(e.core.document.full().unwrap(), &e.effective_recipe(), 0);
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let painter = ui.painter().clone();
        let gpu = crate::app::develop::viewport::GpuHdr {
            whole: Some(hdr.job()),
            region: None,
            region_drawn: false,
            cpu_master: false,
        };
        let due = e.hdr_preview_due();
        e.hdr_preview_ui(&painter, ui.max_rect(), &g, due, None, gpu);
    });
    output.textures_delta.clear();
    assert!(e.view.hdr_shown);
}

/// An HDR edit's render asks the GPU for its master at the headroom due, and renders
/// again when the display's headroom moves or the master stops being due; nothing
/// else renders it again.
#[test]
fn an_hdr_edits_render_asks_for_the_master_at_the_headroom_due() {
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    e.schedule();
    let asked = e.preview.last_hdr.expect("the master is due");
    assert!((asked.headroom - 4.).abs() < 0.1);
    let id = e.preview.task.id();
    e.follow_hdr_display();
    assert_eq!(e.preview.task.id(), id, "nothing changed");
    e.view.hdr_display.headroom = 4.1;
    e.follow_hdr_display();
    assert_eq!(e.preview.task.id(), id, "within a tenth of a stop");
    e.view.hdr_display.headroom = 8.;
    e.follow_hdr_display();
    assert_ne!(e.preview.task.id(), id);
    assert!((e.preview.last_hdr.unwrap().headroom - 8.).abs() < 0.1);
    e.core.document.edit.setup_mut().hdr.enabled = false;
    e.follow_hdr_display();
    assert_eq!(e.preview.last_hdr, None, "an SDR edit asks for no master");
}

/// Preview for SDR display shows an HDR edit's SDR rendition on an HDR display, as
/// Lightroom's does: no master is due on either side, the histogram is the SDR
/// rendition's and the window doesn't wait for the display. It is a view choice: the
/// edit is the same with it on and off, and turning it off shows the master again.
#[test]
fn preview_for_sdr_display_shows_the_sdr_rendition_and_leaves_the_edit() {
    use crate::app::develop::before_after::{Axis, Compare};
    use crate::app::develop::hdr_histogram::Source;
    use crate::app::develop::hdr_preview::Presentation;
    use crate::app::develop::viewport::SDR_PREVIEW;
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    assert!(e.hdr_preview_due().is_ok());
    let recipe = e.core.document.edit.recipe().clone();
    e.view.sdr_preview = true;
    assert_eq!(e.hdr_preview_due().unwrap_err(), SDR_PREVIEW);
    assert_eq!(e.hdr_presentation(), Presentation::Sdr(SDR_PREVIEW));
    assert!(matches!(e.histogram_source(), Source::Sdr(Some(why)) if why == SDR_PREVIEW));
    assert!(e.hdr_histogram_master().is_none());
    e.core.document.before = Some(recipe.clone());
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    e.schedule_sides();
    assert_eq!(
        e.hdr_side_due(crate::app::develop::before_after::Side::Before)
            .unwrap_err(),
        SDR_PREVIEW
    );
    e.view.compare = Compare::Off;
    // An SDR display: nothing to wait for while the SDR rendition is asked for.
    e.view.hdr_display = Default::default();
    assert!(!e.hdr_awaits_display());
    assert_eq!(
        e.core.document.edit.recipe(),
        &recipe,
        "a view choice, not an edit"
    );
    e.view.sdr_preview = false;
    assert!(e.hdr_awaits_display());
    e.view.hdr_display = hdr_editor(&ctx).view.hdr_display;
    assert!(e.hdr_preview_due().is_ok());
}

/// A Sony shot at 16:9 embeds a 16:9 JPEG, its aspect-ratio crop of the 3:2
/// sensor (#1256). Until the first render, that JPEG fills the photo's crop
/// rather than being stretched over the whole frame and clipped to the crop;
/// a camera JPEG of the whole frame still sits on the whole frame. So it does
/// while the RAW decodes, its frame known from the metadata alone.
#[test]
fn the_camera_jpeg_sits_on_the_frame_it_shows() {
    // 16:9 of a 3:2 frame: the middle 27/32 of its height.
    let wide = [0., 5. / 64., 1., 59. / 64.];
    let cases = [([160, 90], wide), ([150, 100], [0., 0., 1., 1.])];
    for (decoded, (jpeg, frame)) in [true, false]
        .into_iter()
        .flat_map(|d| cases.map(|c| (d, c)))
    {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.core.module = Module::Develop;
        let (load, _) = e.core.document.start_load();
        let metadata = Metadata {
            width: 600,
            height: 400,
            wb: [1.; 3],
            make: "Sony".into(),
            camera_crop: Some(wide),
            ..Default::default()
        };
        if decoded {
            e.core.document.set_image(Arc::new(CameraImage {
                recovered: Default::default(),
                width: 600,
                height: 400,
                pixels: vec![[0.2; 3]; 240_000].into(),
                metadata,
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            }));
        } else {
            e.core.document.metadata = Some(metadata);
        }
        e.core.document.edit.setup_mut().crop = wide;
        e.core
            .tx
            .send(crate::app::worker::Event::Embedded {
                id: load,
                image: image::RgbImage::new(jpeg[0], jpeg[1]),
            })
            .unwrap();
        e.events(&ctx);
        assert!(e.preview.embedded);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 400.))),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        let texture = e.preview.texture.as_ref().unwrap().id();
        let drawn = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh),
                _ => None,
            })
            .expect("the camera JPEG is drawn")
            .calc_bounds();
        let crop = e.view.shown_rect.expect("the photo is drawn");
        let size = crop.size() / Vec2::new(wide[2] - wide[0], wide[3] - wide[1]);
        let whole = crop.min - Vec2::new(wide[0], wide[1]) * size;
        let want = Rect::from_min_max(
            whole + Vec2::new(frame[0], frame[1]) * size,
            whole + Vec2::new(frame[2], frame[3]) * size,
        );
        assert!(
            (drawn.min - want.min).length() < 0.5 && (drawn.max - want.max).length() < 0.5,
            "a {jpeg:?} JPEG drawn at {drawn:?}, not {want:?} (decoded: {decoded})"
        );
    }
}

/// A photo of `width` × `height` pixels, decoded at half size (a RAW's draft)
/// when `draft`; its metadata gives the full size.
fn photo_of(width: u32, height: u32, draft: bool) -> (Metadata, Arc<CameraImage>) {
    let metadata = Metadata {
        width,
        height,
        ..crate::app::testing::blue_image().metadata.clone()
    };
    let (w, h) = if draft {
        (width / 2, height / 2)
    } else {
        (width, height)
    };
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: vec![[0.1; 3]; (w * h) as usize].into(),
        metadata: metadata.clone(),
        fast: draft,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    (metadata, image)
}

/// Where a frame drew `texture`, and the zoom slider's knob.
struct Drawn {
    texture: Option<Rect>,
    knob: f32,
}

fn draw_frame(e: &mut Editor, texture: Option<egui::TextureId>) -> Drawn {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    let mut drawn = Drawn {
        texture: None,
        knob: f32::NAN,
    };
    let mut knobs = 0;
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Mesh(mesh) if Some(mesh.texture_id) == texture => {
                drawn.texture = Some(mesh.calc_bounds());
            }
            egui::Shape::Circle(c) if c.radius == 6. && c.fill == egui::Color32::WHITE => {
                drawn.knob = c.center.x;
                knobs += 1;
            }
            _ => {}
        }
    }
    assert_eq!(knobs, 1, "one zoom slider");
    drawn
}

/// Moving on to the next photo keeps the zoom and where it looks, in Develop as
/// in the Loupe and in Lightroom, rather than going back to Fit.
#[test]
fn moving_on_keeps_the_zoom() -> anyhow::Result<()> {
    let (_dir, _ctx, mut e, [a, b]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    e.develop_catalog_photo(a);
    e.set_zoom(1.);
    e.view.zoom.pan = [0.3, 0.6];
    e.develop_catalog_photo(b);
    assert_eq!(e.core.document.catalog_photo, Some(b));
    assert!(e.view.zoom.on);
    assert_eq!(e.view.zoom.level, 1.);
    assert_eq!(e.view.zoom.pan, [0.3, 0.6]);
    Ok(())
}

/// The next photo opened zoomed in keeps the slider's fit until its own is
/// known; a photo closed lets go of it.
#[test]
fn the_last_fit_goes_with_the_photo_closed() {
    let mut view = crate::app::develop::state::ViewState {
        last_fit: Some(0.25),
        ..Default::default()
    };
    view.next_document();
    assert_eq!(view.last_fit, Some(0.25));
    view.clear_document();
    assert_eq!(view.last_fit, None);
}

/// Crop open in Develop, then zoomed in in the Loupe (the zoom is shared): the
/// next photo opens zoomed in, with Crop closed, as one cannot crop zoomed in.
#[test]
fn the_next_photo_opened_zoomed_in_closes_crop() -> anyhow::Result<()> {
    use crate::app::develop::state::Tool;
    let (_dir, _ctx, mut e, [a, b]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    e.develop_catalog_photo(a);
    e.view.set_tool(Tool::Crop);
    e.view.zoom.set(1.);
    e.develop_catalog_photo(b);
    assert_eq!(e.core.document.catalog_photo, Some(b));
    assert!(e.view.zoom.on);
    assert!(!e.view.is(Tool::Crop));
    // At Fit, Crop stays open from photo to photo.
    e.view.zoom.set(0.);
    e.view.set_tool(Tool::Crop);
    e.develop_catalog_photo(a);
    assert!(e.view.is(Tool::Crop));
    Ok(())
}

/// Zoomed in, a photo that couldn't be opened before its size was read shows
/// its preview behind the message, at Fit, rather than nothing.
#[test]
fn a_photo_that_fails_to_open_zoomed_in_shows_its_preview() -> anyhow::Result<()> {
    let (_dir, ctx, mut e, [a, b]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    e.develop_catalog_photo(a);
    e.set_zoom(1.);
    e.develop_catalog_photo(b);
    e.core.document.invalidate_load();
    let preview = egui::ColorImage::new([16, 12], vec![egui::Color32::GRAY; 16 * 12]);
    crate::app::develop::state::Picture::upload(&mut e.preview.stand_in, &ctx, "stand-in", preview);
    let preview = e.preview.stand_in.as_ref().map(|p| p.id());
    assert_eq!(draw_frame(&mut e, preview).texture, None, "still opening");
    e.core.document.failed = Some("unreadable".into());
    let drawn = draw_frame(&mut e, preview).texture.expect("the preview");
    assert!(
        drawn.width() <= 1200. && drawn.height() <= 800.,
        "at Fit: {drawn:?}"
    );
    Ok(())
}

/// Zoomed in, the camera's JPEG, which a photo on a network volume brings before
/// its size is read, isn't shown at Fit meanwhile: it shows once it can be
/// placed at the zoom level.
#[test]
fn zoomed_in_the_camera_jpeg_waits_for_the_photo_size() -> anyhow::Result<()> {
    let (_dir, ctx, mut e, [a, b]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    e.develop_catalog_photo(a);
    e.set_zoom(1.);
    e.develop_catalog_photo(b);
    let (load, _) = e.core.document.start_load();
    e.core
        .tx
        .send(Event::Embedded {
            id: load,
            image: image::RgbImage::new(160, 120),
        })
        .unwrap();
    e.events(&ctx);
    let jpeg = e.preview.texture.as_ref().map(|t| t.id());
    assert!(jpeg.is_some() && e.preview.embedded);
    assert_eq!(draw_frame(&mut e, jpeg).texture, None, "the JPEG at Fit");
    let (metadata, _) = photo_of(1600, 1200, false);
    e.core.document.metadata = Some(metadata);
    let drawn = draw_frame(&mut e, jpeg).texture.expect("the JPEG");
    assert_eq!(drawn.size(), Vec2::new(1600., 1200.));
    Ok(())
}

/// Zoomed in, a 100% region rendered from a RAW's half-size draft stays where
/// it shows when the full-size image replaces the draft, until a render of
/// that lands: its pixels are the draft's, not the full-size image's.
#[test]
fn a_draft_region_stays_in_place_when_the_full_size_image_arrives() -> anyhow::Result<()> {
    let (_dir, ctx, mut e, [a, _]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    // Only the results sent here arrive: the renderer takes a job and holds it.
    crate::app::task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = crate::app::worker::holding(taken_tx, release);
    e.develop_catalog_photo(a);
    e.core.document.invalidate_load();
    let (metadata, draft) = photo_of(1600, 1200, true);
    e.core.document.metadata = Some(metadata);
    e.core.document.set_image(draft);
    e.set_zoom(1.);
    draw_frame(&mut e, None);
    draw_frame(&mut e, None);
    let id = e.preview.task.id();
    assert!(matches!(
        e.preview.pending.mode,
        crate::app::develop::state::TextureMode::Region(_)
    ));
    while taken.recv_timeout(std::time::Duration::from_secs(5))? != id {}
    let [w, h] = match e.preview.pending.mode {
        crate::app::develop::state::TextureMode::Region([_, _, w, h]) => [w, h],
        _ => unreachable!(),
    };
    e.core
        .tx
        .send(Event::Rendered {
            id,
            pane: crate::app::worker::Pane::After,
            preview: crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: w,
                    height: h,
                    pixels: vec![[0.5; 3]; (w * h) as usize],
                },
                display_rgb: vec![128; (w * h * 3) as usize],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: crate::app::worker::RenderStage::Fit,
            status: "draft".into(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    let region = e.preview.region.as_ref().map(|p| p.id());
    let drafted = draw_frame(&mut e, region).texture.expect("the region");
    let (_, full) = photo_of(1600, 1200, false);
    e.core.document.set_image(full);
    let replaced = draw_frame(&mut e, region).texture.expect("the region");
    assert_eq!(replaced, drafted);
    Ok(())
}

/// Zoomed in, the next photo shows zoomed from its first frame: its stored
/// preview while it opens, then a RAW's half-size draft, enlarged to the level
/// chosen, never at Fit or at twice the scale; and the zoom slider holds still
/// throughout, 100% counted in the full-size photo's pixels.
#[test]
fn the_next_photo_shows_at_the_zoom_from_its_first_frame() -> anyhow::Result<()> {
    let (_dir, ctx, mut e, [a, b]) = crate::app::testing::two_photo_editor()?;
    e.core.module = Module::Develop;
    // What the loads bring (the fixtures don't decode) is set by hand instead.
    e.develop_catalog_photo(a);
    e.core.document.invalidate_load();
    let (metadata, image) = photo_of(1600, 1200, false);
    e.core.document.metadata = Some(metadata);
    e.core.document.set_image(image);
    e.set_pixels(&ctx, false, [16, 12], &[90; 16 * 12 * 3], None, None);
    e.set_zoom(1.);
    // The second frame's toolbar knows the size of the view the first laid out.
    draw_frame(&mut e, None);
    let photo = draw_frame(&mut e, None);
    assert_eq!(e.view.shown_rect.unwrap().size(), Vec2::new(1600., 1200.));
    let knob = photo.knob;

    e.develop_catalog_photo(b);
    e.core.document.invalidate_load();
    let stand_in = egui::ColorImage::new([16, 12], vec![egui::Color32::GRAY; 16 * 12]);
    crate::app::develop::state::Picture::upload(
        &mut e.preview.stand_in,
        &ctx,
        "stand-in",
        stand_in,
    );
    let stand_in = e.preview.stand_in.as_ref().map(|p| p.id());
    // Its size not yet read: no preview at Fit, and the knob stays.
    let opening = draw_frame(&mut e, stand_in);
    assert_eq!(opening.texture, None, "the preview at Fit");
    assert_eq!(opening.knob, knob);
    // Its metadata read: the preview at 100% of the full-size photo.
    let (metadata, full) = photo_of(1600, 1200, false);
    e.core.document.metadata = Some(metadata);
    let read = draw_frame(&mut e, stand_in);
    assert_eq!(read.texture.unwrap().size(), Vec2::new(1600., 1200.));
    assert_eq!(read.knob, knob);
    // The half-size draft, then the full-size image: the same.
    let (_, draft) = photo_of(1600, 1200, true);
    e.core.document.set_image(draft);
    e.set_pixels(&ctx, false, [16, 12], &[90; 16 * 12 * 3], None, None);
    let shown = draw_frame(&mut e, None);
    assert_eq!(e.view.shown_rect.unwrap().size(), Vec2::new(1600., 1200.));
    assert_eq!(shown.knob, knob);
    let viewport = e.view.viewport;
    assert_eq!(
        e.fit_level(),
        Some((viewport.x / 1600.).min(viewport.y / 1200.))
    );
    e.core.document.set_image(full);
    let full = draw_frame(&mut e, None);
    assert_eq!(e.view.shown_rect.unwrap().size(), Vec2::new(1600., 1200.));
    assert_eq!(full.knob, knob);
    Ok(())
}

/// The turns between two orientations are counted as the photo is shown: under a
/// single mirror, Rotate Right lowers the recorded turns and still shows clockwise.
#[test]
fn turns_between_orientations_count_as_shown() {
    use crate::app::develop::state::Orientation;
    use crate::model::orientation::{QuarterTurn, turn};
    for flips in [(false, false), (true, false), (false, true), (true, true)] {
        let mut r = crate::model::recipe::Recipe {
            flip_x: flips.0,
            flip_y: flips.1,
            ..Default::default()
        };
        let then = Orientation::of(&r);
        turn(&mut r, QuarterTurn::Right);
        assert_eq!(then.turns_to(Orientation::of(&r)), Some(1), "{flips:?}");
        turn(&mut r, QuarterTurn::Right);
        turn(&mut r, QuarterTurn::Right);
        assert_eq!(then.turns_to(Orientation::of(&r)), Some(3), "{flips:?}");
        r.flip_x = !r.flip_x;
        assert_eq!(then.turns_to(Orientation::of(&r)), None, "{flips:?}");
    }
}

/// An editor in Develop with a 400 × 400 photo shown, and a frame drawing its
/// viewport `size` points large with `events`.
fn editor_in_develop(ctx: &egui::Context) -> Editor {
    let mut e = Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    let (_, image) = photo_of(400, 400, false);
    e.core.document.set_image(image);
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    e
}
/// [`editor_in_develop`] with the vectorscope's sample points on.
fn editor_placing_sample_points(ctx: &egui::Context) -> Editor {
    let mut e = editor_in_develop(ctx);
    e.view.vectorscope.shown = true;
    e.toggle_sample_points();
    e
}
fn viewport_frame(ctx: &egui::Context, e: &mut Editor, size: Vec2, events: Vec<egui::Event>) {
    viewport_frame_holding(ctx, e, size, events, egui::Modifiers::NONE);
}
/// [`viewport_frame`], returning whether the sample points asked for the
/// frame to be drawn again; other parts of the viewport may ask anyway.
fn viewport_frame_repaints(
    ctx: &egui::Context,
    e: &mut Editor,
    size: Vec2,
    events: Vec<egui::Event>,
) -> bool {
    viewport_frame(ctx, e, size, events);
    // egui hands a pass the requests the pass before it made; this one draws
    // the viewport too, so the next frame's hit test still finds it.
    let mut causes = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        },
        |ui| {
            causes = ui.ctx().repaint_causes();
            e.reference_and_viewport_ui(ui);
        },
    );
    output.textures_delta.clear();
    causes
        .iter()
        .any(|cause| cause.file.ends_with("sample_points.rs"))
}
/// [`viewport_frame`] with `modifiers` held.
fn viewport_frame_holding(
    ctx: &egui::Context,
    e: &mut Editor,
    size: Vec2,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events: [egui::Event::ModifiersChanged(modifiers)]
                .into_iter()
                .chain(events)
                .collect(),
            ..Default::default()
        },
        |ui| {
            e.reference_and_viewport_ui(ui);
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
fn click_at(ctx: &egui::Context, e: &mut Editor, size: Vec2, at: Pos2) {
    viewport_frame(
        ctx,
        e,
        size,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    viewport_frame(ctx, e, size, vec![primary(at, false)]);
}

/// With the sample points on, a click on the photo puts its one point where it
/// lands instead of zooming, another click moves it there, and a drag moves it
/// along. Hidden, they leave the clicks to the zoom again and keep the point;
/// another photo starts without one, with the points still on.
#[test]
fn a_click_places_the_photos_one_sample_point() {
    let ctx = egui::Context::default();
    let mut e = editor_placing_sample_points(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    let photo = e.view.shown_rect.expect("the photo drawn");
    let at = |u: f32, v: f32| photo.min + Vec2::new(u * photo.width(), v * photo.height());
    let near = |a: &[[f32; 2]], b: [f32; 2]| matches!(a, [a] if (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01);

    click_at(&ctx, &mut e, size, at(0.25, 0.5));
    assert!(near(e.view.sample_points.edit(), [0.25, 0.5]));
    assert!(!e.view.zoom.on, "a click places the point, not zooms");
    click_at(&ctx, &mut e, size, at(0.75, 0.25));
    assert!(
        near(e.view.sample_points.edit(), [0.75, 0.25]),
        "moved, not added"
    );

    let (from, to) = (at(0.2, 0.2), at(0.6, 0.8));
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(from + (to - from) / 2.)],
    );
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(to)]);
    assert!(
        near(e.view.sample_points.edit(), [0.6, 0.8]),
        "follows the drag"
    );
    viewport_frame(&ctx, &mut e, size, vec![primary(to, false)]);
    assert!(!e.view.zoom.on);

    e.toggle_sample_points();
    click_at(&ctx, &mut e, size, at(0.5, 0.5));
    assert!(e.view.zoom.on, "hidden, a click zooms again");
    e.toggle_sample_points();
    assert!(
        near(e.view.sample_points.edit(), [0.6, 0.8]),
        "kept while hidden"
    );

    e.view.next_document();
    assert!(e.view.sample_points.edit().is_empty());
    assert!(e.view.sample_points.on());
}

/// [`click_at`] with `modifiers` held.
fn click_holding(
    ctx: &egui::Context,
    e: &mut Editor,
    size: Vec2,
    at: Pos2,
    modifiers: egui::Modifiers,
) {
    let events = vec![egui::Event::PointerMoved(at), primary(at, true)];
    viewport_frame_holding(ctx, e, size, events, modifiers);
    viewport_frame_holding(ctx, e, size, vec![primary(at, false)], modifiers);
}

/// Shift-click adds a point after the others; the pointer over one's ring
/// fades the others back; a plain drag begun
/// on one moves that one alone, by where it was grabbed; Option-click on one
/// removes it; and a plain click elsewhere leaves a single point again.
#[test]
fn shift_click_adds_sample_points_and_a_plain_click_leaves_one() {
    let ctx = egui::Context::default();
    let mut e = editor_placing_sample_points(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    let photo = e.view.shown_rect.expect("the photo drawn");
    let at = |u: f32, v: f32| photo.min + Vec2::new(u * photo.width(), v * photo.height());
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
    let shift = egui::Modifiers::SHIFT;

    click_at(&ctx, &mut e, size, at(0.2, 0.2));
    click_holding(&ctx, &mut e, size, at(0.5, 0.5), shift);
    click_holding(&ctx, &mut e, size, at(0.8, 0.3), shift);
    let points = e.view.sample_points.edit().to_vec();
    assert_eq!(points.len(), 3, "{points:?}");
    assert!(close(points[2], [0.8, 0.3]), "added last: {points:?}");
    assert!(!e.view.zoom.on);

    // The pointer over a ring focuses that point alone, for its cross too.
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(at(0.8, 0.3))],
    );
    let focused = |e: &Editor| {
        (0..3)
            .map(|i| e.view.sample_points.focused(false, i))
            .collect::<Vec<_>>()
    };
    assert_eq!(focused(&e), [false, false, true]);
    let shown = &e.view.sample_points;
    assert!(
        (0..3).all(|i| !shown.faded(false, i)),
        "nothing fades for a point under the pointer on the photo"
    );
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(at(0.35, 0.8))],
    );
    assert_eq!(focused(&e), [false; 3], "none off the rings");

    // Grabbed a little off its middle, the second point moves by the drag.
    let (from, to) = (
        at(0.5, 0.5) + Vec2::new(2., 1.),
        at(0.6, 0.7) + Vec2::new(2., 1.),
    );
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved((from + to.to_vec2()) / 2.)],
    );
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(to)]);
    viewport_frame(&ctx, &mut e, size, vec![primary(to, false)]);
    let moved = e.view.sample_points.edit().to_vec();
    assert_eq!(moved.len(), 3, "the others kept: {moved:?}");
    assert!(close(moved[1], [0.6, 0.7]), "{moved:?}");
    assert!(close(moved[0], points[0]) && close(moved[2], points[2]));

    click_holding(&ctx, &mut e, size, at(0.6, 0.7), egui::Modifiers::ALT);
    let left = e.view.sample_points.edit().to_vec();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(close(left[1], [0.8, 0.3]), "the third is second now");

    click_at(&ctx, &mut e, size, at(0.4, 0.9));
    let one = e.view.sample_points.edit();
    assert!(matches!(one, [p] if close(*p, [0.4, 0.9])), "{one:?}");
}

/// The scope and histogram draw before the photo, so with the pointer
/// coming to rest on a ring, or off it, they marked the points with the
/// focus before; the frame that changes the focus asks to be drawn again,
/// and one that leaves it doesn't.
#[test]
fn a_point_focused_or_let_go_on_the_photo_draws_the_scope_again() {
    let ctx = egui::Context::default();
    let mut e = editor_placing_sample_points(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    let photo = e.view.shown_rect.expect("the photo drawn");
    let at = |u: f32, v: f32| photo.min + Vec2::new(u * photo.width(), v * photo.height());
    click_at(&ctx, &mut e, size, at(0.2, 0.2));
    click_holding(&ctx, &mut e, size, at(0.8, 0.8), egui::Modifiers::SHIFT);
    let moved = |e: &mut Editor, to: Pos2| {
        viewport_frame_repaints(&ctx, e, size, vec![egui::Event::PointerMoved(to)])
    };
    moved(&mut e, at(0.5, 0.3));
    moved(&mut e, at(0.5, 0.4));
    assert!(!moved(&mut e, at(0.5, 0.5)), "no focus changed");
    assert!(moved(&mut e, at(0.8, 0.8)), "onto a ring");
    assert!(e.view.sample_points.focused(false, 1));
    assert!(moved(&mut e, at(0.5, 0.5)), "off it");
    assert!(!e.view.sample_points.focused(false, 1));
}

/// A tool opened while a point's ring is under the pointer takes the photo's
/// pointer, and so leaves no point focused; nor does
/// another photo opening, whose edit point that was is gone.
#[test]
fn a_tool_or_another_photo_leaves_no_sample_point_focused() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_placing_sample_points(&ctx);
    let (_, reference) = photo_of(300, 200, false);
    let photo = crate::catalog::PhotoId(9);
    e.show_reference(photo, reference, Default::default());
    let size = Vec2::new(400., 200.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    let edit = e.view.shown_rect.expect("the edit drawn");
    let at = |u: f32, v: f32| edit.min + Vec2::new(u * edit.width(), v * edit.height());
    click_at(&ctx, &mut e, size, Pos2::new(100., 100.));
    click_at(&ctx, &mut e, size, at(0.2, 0.2));
    click_holding(&ctx, &mut e, size, at(0.8, 0.8), egui::Modifiers::SHIFT);
    let focused = |e: &Editor| {
        let points = &e.view.sample_points;
        [
            points.focused(false, 0),
            points.focused(false, 1),
            points.focused(true, 0),
        ]
    };
    let hover = |e: &mut Editor| {
        viewport_frame(&ctx, e, size, vec![egui::Event::PointerMoved(at(0.8, 0.8))]);
    };
    hover(&mut e);
    assert_eq!(focused(&e), [false, true, false]);
    e.view.set_tool(Tool::Remove);
    hover(&mut e);
    assert_eq!(focused(&e), [false; 3], "the tool has the pointer");

    e.view.set_tool(Tool::None);
    hover(&mut e);
    assert_eq!(focused(&e), [false, true, false]);
    e.view.sample_points.clear_document();
    assert_eq!(
        focused(&e),
        [false; 3],
        "the focused point went with its photo"
    );
}

/// In Reference View, a click on the reference photo puts the reference's
/// point there instead of zooming the reference, and leaves the edit's; a
/// click on the edit places only the edit's.
#[test]
fn in_reference_view_a_click_places_the_references_sample_point() {
    let ctx = egui::Context::default();
    let mut e = editor_placing_sample_points(&ctx);
    let (_, reference) = photo_of(300, 200, false);
    let photo = crate::catalog::PhotoId(9);
    e.show_reference(photo, reference, Default::default());
    let size = Vec2::new(400., 200.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    let edit = e.view.shown_rect.expect("the edit drawn");
    // The reference's panel is on the left, its photo fitted under its header.
    assert!(edit.left() >= 199., "{edit:?}");
    let shown = e
        .reference
        .drawn
        .as_ref()
        .expect("the reference drawn")
        .shown;
    assert!(shown.photo.right() <= 200., "{:?}", shown.photo);
    click_at(&ctx, &mut e, size, shown.photo.center());
    let &[placed] = e.view.sample_points.reference(Some(photo)) else {
        panic!("placed");
    };
    assert!(
        (placed[0] - 0.5).abs() < 0.02 && (placed[1] - 0.5).abs() < 0.02,
        "{placed:?}"
    );
    assert!(e.view.sample_points.edit().is_empty());
    assert!(!e.reference.zoom.on, "the reference is not zoomed");
    click_at(&ctx, &mut e, size, edit.center());
    assert_eq!(e.view.sample_points.edit().len(), 1);
    assert_eq!(e.view.sample_points.reference(Some(photo)), [placed]);
    assert!(!e.view.zoom.on);
}

/// [`viewport_frame`] followed by view reconciliation, as the app draws it.
fn editing_frame(ctx: &egui::Context, e: &mut Editor, size: Vec2, events: Vec<egui::Event>) {
    e.ensure_aspect_read();
    viewport_frame(ctx, e, size, events);
    e.reconcile_view();
}
fn edit_click(ctx: &egui::Context, e: &mut Editor, size: Vec2, at: Pos2) {
    editing_frame(
        ctx,
        e,
        size,
        vec![egui::Event::PointerMoved(at), primary(at, true)],
    );
    editing_frame(ctx, e, size, vec![primary(at, false)]);
}

/// In Reference View the tools stay open and act on the edit alone: a crop drag
/// begun on the reference pans it and leaves the crop, one on the edit moves it.
#[test]
fn in_reference_view_crop_acts_on_the_edit_alone() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let (_, reference) = photo_of(300, 200, false);
    e.show_reference(crate::catalog::PhotoId(9), reference, Default::default());
    e.core.document.edit.setup_mut().crop = [0.25, 0.25, 0.75, 0.75];
    e.view.toggle(Tool::Crop);
    let size = Vec2::new(400., 200.);
    editing_frame(&ctx, &mut e, size, vec![]);
    let edit = e.view.shown_rect.expect("the edit drawn");
    let drag = |e: &mut Editor, from: Pos2, by: Vec2| {
        editing_frame(
            &ctx,
            e,
            size,
            vec![egui::Event::PointerMoved(from), primary(from, true)],
        );
        editing_frame(
            &ctx,
            e,
            size,
            vec![egui::Event::PointerMoved(from + by / 2.)],
        );
        editing_frame(&ctx, e, size, vec![egui::Event::PointerMoved(from + by)]);
        editing_frame(&ctx, e, size, vec![primary(from + by, false)]);
    };
    drag(&mut e, Pos2::new(100., 100.), Vec2::new(30., 0.));
    assert_eq!(e.core.document.edit.recipe().crop, [0.25, 0.25, 0.75, 0.75]);
    assert!(e.view.is(Tool::Crop));
    drag(&mut e, edit.center(), Vec2::new(10., 0.));
    assert_ne!(e.core.document.edit.recipe().crop, [0.25, 0.25, 0.75, 0.75]);
}

/// Zoomed in, the edit runs on under the reference; the White Balance dropper
/// picks only where the edit shows.
#[test]
fn in_reference_view_the_dropper_picks_only_on_the_edit() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let (_, reference) = photo_of(300, 200, false);
    e.show_reference(crate::catalog::PhotoId(9), reference, Default::default());
    e.view.zoom.on = true;
    e.view.toggle(Tool::WhiteBalance);
    let size = Vec2::new(400., 200.);
    editing_frame(&ctx, &mut e, size, vec![]);
    let edit = e.view.shown_rect.expect("the edit drawn");
    let on_reference = Pos2::new(150., 100.);
    assert!(edit.contains(on_reference), "{edit:?}");
    let before = e.core.document.edit.recipe().clone();
    edit_click(&ctx, &mut e, size, on_reference);
    assert!(
        *e.core.document.edit.recipe() == before,
        "picked under the reference"
    );
    assert!(e.view.is(Tool::WhiteBalance));
    edit_click(&ctx, &mut e, size, Pos2::new(300., 100.));
    assert!(!e.view.is(Tool::WhiteBalance), "picked on the edit");
}

/// An editor in Reference View: the edit on the right of a 400 × 200 viewport,
/// the reference developed and drawn on the left.
fn editor_beside_a_reference(ctx: &egui::Context) -> Editor {
    let mut e = editor_in_develop(ctx);
    let (_, reference) = photo_of(300, 200, false);
    e.show_reference(crate::catalog::PhotoId(9), reference, Default::default());
    e.preview.reference.texture = Some(
        ctx.load_texture(
            "reference",
            egui::ColorImage::filled([150, 100], egui::Color32::BROWN),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    e
}

/// egui forgets where a press began on the frame it is released: a gradient
/// dragged from the edit and let go over the reference is still made.
#[test]
fn in_reference_view_a_gradient_released_over_the_reference_is_made() {
    let ctx = egui::Context::default();
    let mut e = editor_beside_a_reference(&ctx);
    e.create_mask(crate::app::develop::tools::mask_tool::Kind::Linear, None);
    let size = Vec2::new(400., 200.);
    editing_frame(&ctx, &mut e, size, vec![]);
    let (from, to) = (Pos2::new(300., 100.), Pos2::new(100., 100.));
    editing_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    editing_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(250., 100.))],
    );
    editing_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(to)]);
    editing_frame(&ctx, &mut e, size, vec![primary(to, false)]);
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
}

/// A click on the reference zooms it alone, with or without a tool open.
#[test]
fn in_reference_view_a_click_zooms_the_reference() {
    use crate::app::develop::state::Tool;
    let size = Vec2::new(400., 200.);
    for tool in [Tool::None, Tool::Crop, Tool::Mask] {
        let ctx = egui::Context::default();
        let mut e = editor_beside_a_reference(&ctx);
        e.view.set_tool(tool);
        editing_frame(&ctx, &mut e, size, vec![]);
        edit_click(&ctx, &mut e, size, Pos2::new(100., 100.));
        assert!(e.reference.zoom.on, "{tool:?}");
        assert!(!e.view.zoom.on, "{tool:?}");
        assert_eq!(e.view.tool(), tool);
    }
}

/// The Straighten ruler's grid is upright whichever way round the overlay chosen
/// was turned: a grid has one orientation.
#[test]
fn the_straighten_rulers_grid_stays_upright_after_a_turned_spiral() {
    use crate::app::develop::tools::crop_tool::{CropGuides, Guide, GuideShow, Ruler};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.view.crop_guides = CropGuides::new(Guide::GoldenSpiral, 3, GuideShow::Auto);
    e.view.ruler = Ruler::Drawing {
        from: Pos2::new(10., 10.),
        to: Pos2::new(200., 30.),
    };
    // Squares a twelfth of the long edge, 25 points, from the top-left corner.
    let lines = e.crop_guide_lines([300., 170.]);
    assert_eq!(lines[0], [[25., 0.], [25., 170.]]);
    let across: Vec<_> = lines.iter().filter(|l| l[0][1] == l[1][1]).collect();
    assert_eq!(across[0], &[[0., 25.], [300., 25.]]);
    assert_eq!(across.len(), 6);
    // With the ruler put away, the spiral is drawn as it was turned.
    e.view.ruler = Ruler::Off;
    assert_eq!(
        e.crop_guide_lines([300., 170.]),
        e.view.crop_guides.lines([300., 170.])
    );
}

/// A slider's threshold view of an edit with HDR on judges its master, as Lightroom
/// Classic 15.6's does: by the display's headroom now, to a tenth of a stop (none
/// where no HDR shows), and in Visualize HDR's colors while it is on. Under Preview
/// for SDR display, with HDR off or where the master is refused, it judges the SDR
/// rendition. While it shows on an HDR-capable display, the window keeps asking for
/// EDR, which the headroom it marks by needs on macOS; on an SDR display it does not.
#[test]
fn a_threshold_view_of_an_hdr_edit_judges_its_master() {
    use crate::app::develop::state::AltView;
    use crate::app::shell::display::HdrDisplay;
    use crate::app::worker::Overlay;
    use crate::develop::HdrThreshold;
    use crate::rendered::ClipSide;
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    e.view.hdr_display.headroom = 2.9;
    e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    let judged = |e: &crate::app::Editor| match e.overlay() {
        Overlay::Threshold(ClipSide::Highlights, hdr) => hdr,
        other => panic!("{other:?}"),
    };
    let master = judged(&e).expect("the master");
    assert!((master.headroom - 1.5f32.exp2()).abs() < 1e-4, "{master:?}");
    assert!(!master.visualize);
    e.view.visualize_hdr = true;
    assert!(judged(&e).unwrap().visualize, "Visualize HDR");
    e.view.visualize_hdr = false;
    e.view.hdr_display = HdrDisplay::default();
    assert_eq!(
        judged(&e),
        Some(HdrThreshold {
            headroom: 1.,
            visualize: false
        }),
        "an SDR display"
    );
    // On an SDR display, holding Alt does not ask the window for EDR.
    let g =
        crate::develop::Geometry::new(e.core.document.full().unwrap(), &e.effective_recipe(), 0);
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let painter = ui.painter().clone();
        let due = e.hdr_preview_due();
        e.hdr_preview_ui(&painter, ui.max_rect(), &g, due, None, Default::default());
    });
    output.textures_delta.clear();
    assert!(!e.view.hdr_shown, "SDR display does not ask for EDR");
    e.view.hdr_display = HdrDisplay {
        headroom: 4.,
        potential: 16.,
        float_surface: true,
        ..HdrDisplay::default()
    };
    e.view.sdr_preview = true;
    assert_eq!(judged(&e), None, "Preview for SDR display");
    e.view.sdr_preview = false;
    e.core.document.edit.setup_mut().effects.clarity = 0.6;
    assert_eq!(judged(&e), None, "refused in HDR");
    e.core.document.edit.setup_mut().effects.clarity = 0.;
    // A photo without a camera matrix has no profile to render its master with.
    let blue = e.core.document.full().unwrap().clone();
    let mut bare = (*blue).clone();
    bare.metadata.cam_xyz = [[0.; 3]; 3];
    e.core.document.set_image(std::sync::Arc::new(bare));
    let profile = e.core.document.edit.recipe().profile.clone();
    e.core.document.edit.setup_mut().profile = None;
    assert!(e.core.document.full().is_some());
    assert_eq!(judged(&e), None, "a profile that renders no HDR");
    e.core.document.edit.setup_mut().profile = profile;
    e.core.document.set_image(blue);
    e.core.document.edit.setup_mut().hdr.enabled = false;
    assert_eq!(judged(&e), None, "HDR off");
    e.core.document.edit.setup_mut().hdr.enabled = true;

    // EDR stays asked for while the view shows, though no master is due.
    assert!(
        e.hdr_preview_due().is_err(),
        "a visualization replaces the master"
    );
    let g =
        crate::develop::Geometry::new(e.core.document.full().unwrap(), &e.effective_recipe(), 0);
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let painter = ui.painter().clone();
        let due = e.hdr_preview_due();
        e.hdr_preview_ui(&painter, ui.max_rect(), &g, due, None, Default::default());
    });
    output.textures_delta.clear();
    assert!(e.view.hdr_shown);
}

/// A slider's threshold view of an HDR edit marks the light the display's headroom
/// shows, so a headroom that moves by a tenth of a stop while the slider is held
/// renders it again, though no master is due then; a smaller move doesn't.
#[test]
fn a_threshold_view_renders_again_when_the_headroom_moves() {
    use crate::app::develop::state::AltView;
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    e.view.alt_view = Some(AltView::Threshold(crate::rendered::ClipSide::Highlights));
    e.schedule();
    assert_eq!(e.preview.last_hdr, None, "no master is due under the view");
    let id = e.preview.task.id();
    e.follow_hdr_display();
    assert_eq!(e.preview.task.id(), id, "nothing changed");
    e.view.hdr_display.headroom = 4.1;
    e.follow_hdr_display();
    assert_eq!(e.preview.task.id(), id, "within a tenth of a stop");
    e.view.hdr_display.headroom = 8.;
    e.follow_hdr_display();
    assert_ne!(e.preview.task.id(), id, "the view's headroom moved");
    // The shadows view depends on neither headroom nor Visualize HDR, so moving
    // them does not re-render it.
    e.view.alt_view = Some(AltView::Threshold(crate::rendered::ClipSide::Shadows));
    e.schedule();
    let shadows_id = e.preview.task.id();
    e.view.hdr_display.headroom = 2.;
    e.view.visualize_hdr = true;
    e.follow_hdr_display();
    assert_eq!(
        e.preview.task.id(),
        shadows_id,
        "shadows ignore headroom and Visualize HDR"
    );
}

/// The Basic panel's note names the HDR threshold view once a frame of it lands, as
/// the canvas shows it: not while it renders, not after a render of it failed and
/// the last frame stays, not after an embedded preview replaces the frame, and not
/// after the photo is let go.
#[test]
fn the_basic_note_names_the_hdr_threshold_view_shown() {
    use crate::app::develop::hdr_preview::Presentation;
    use crate::app::develop::state::AltView;
    use crate::rendered::ClipSide;
    let ctx = egui::Context::default();
    let mut e = hdr_editor(&ctx);
    crate::app::task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = crate::app::worker::holding(taken_tx, release);
    let land = |e: &mut crate::app::Editor| {
        e.core
            .tx
            .send(crate::app::worker::Event::Rendered {
                id: e.preview.task.id(),
                pane: crate::app::worker::Pane::After,
                preview: crate::app::worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.; 3]],
                    },
                    display_rgb: vec![0; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                thumbnail: None,
                samples: None,
                scope: None,
                stage: crate::app::worker::RenderStage::Fit,
                status: String::new(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        e.events(&ctx);
    };
    let fail = |e: &mut crate::app::Editor| {
        e.core
            .tx
            .send(crate::app::worker::Event::Failed {
                id: e.preview.task.id(),
                task: crate::app::worker::TaskKind::Render(crate::app::worker::Pane::After),
                error: "failed".into(),
            })
            .unwrap();
        e.events(&ctx);
    };
    let threshold = |e: &crate::app::Editor| {
        matches!(
            e.hdr_presentation(),
            Presentation::Threshold {
                side: ClipSide::Highlights,
                visualize: false
            }
        )
    };
    e.schedule();
    land(&mut e);
    e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    e.schedule();
    assert!(!threshold(&e), "still rendering");
    // The view of the master comes unjudged: it never stands for the edit's
    // histogram, which the HDR histogram measures from the master apart. The SDR
    // rendition's view is judged, and does.
    assert!(!e.preview.pending.measures);
    e.view.sdr_preview = true;
    e.schedule();
    assert!(e.preview.pending.measures, "the SDR rendition's view");
    e.view.sdr_preview = false;
    e.schedule();
    land(&mut e);
    assert!(threshold(&e), "the view landed");
    e.view.alt_view = None;
    e.schedule();
    land(&mut e);
    assert!(!threshold(&e), "the photo again");
    e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    e.schedule();
    fail(&mut e);
    assert!(!threshold(&e), "the view failed; the photo stays");
    e.schedule();
    land(&mut e);
    assert!(threshold(&e));
    // Replacing the whole frame directly (e.g. an embedded JPEG) clears the note.
    e.set_pixels(&ctx, false, [1, 1], &[0; 3], None, None);
    assert!(!threshold(&e), "embedded frame replaces the view");
    e.schedule();
    land(&mut e);
    assert!(threshold(&e));
    // Let go, the photo's render fails: the view's frames go, and the note with them.
    e.view.alt_view = None;
    e.schedule();
    fail(&mut e);
    assert!(!threshold(&e), "the view's frames let go");
    e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    e.schedule();
    land(&mut e);
    assert!(threshold(&e));
    e.preview.clear_document();
    assert!(!threshold(&e), "the photo let go");
}

/// A two-finger scroll of `delta` points over the viewport, as a trackpad
/// sends it.
fn swipe(delta: Vec2) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }
}
/// Frames with no input until egui's smoothed scroll has all been handed out
/// and a zoom has glided to its level.
fn let_scroll_settle(ctx: &egui::Context, e: &mut Editor, size: Vec2) {
    for _ in 0..120 {
        viewport_frame(ctx, e, size, vec![]);
    }
}

/// Zoomed in, a two-finger scroll moves the photo under the fingers both ways
/// at once, as a hand drag does, and edits nothing. At Fit it does nothing.
#[test]
fn a_two_finger_scroll_pans_a_zoomed_in_photo() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    let over = egui::Event::PointerMoved(Pos2::new(100., 100.));
    viewport_frame(&ctx, &mut e, size, vec![over.clone()]);
    let recipe = e.core.document.edit.recipe().clone();
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(30., -20.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!(!e.view.zoom.on);
    assert_eq!(e.view.zoom.pan, [0.5, 0.5]);
    // At 100% the 400-pixel photo is 400 points across.
    e.view.zoom.set(1.);
    viewport_frame(&ctx, &mut e, size, vec![over]);
    // Once the zoom's glide in has ended.
    let_scroll_settle(&ctx, &mut e, size);
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(30., -20.))]);
    let_scroll_settle(&ctx, &mut e, size);
    let [x, y] = e.view.zoom.pan;
    assert!((x - (0.5 - 30. / 400.)).abs() < 1e-4, "{x}");
    assert!((y - (0.5 + 20. / 400.)).abs() < 1e-4, "{y}");
    assert_eq!(&recipe, e.core.document.edit.recipe());
}

/// A scroll past the photo's edge stops there, so scrolling back moves the
/// photo at once rather than first taking up the overshoot.
#[test]
fn a_scroll_past_the_edge_moves_back_at_once() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.zoom.set(1.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(1000., 0.))]);
    let_scroll_settle(&ctx, &mut e, size);
    // The view's centre is half its width, 100 of the photo's 400 points, from
    // the photo's left edge.
    assert!((e.view.zoom.pan[0] - 0.25).abs() < 1e-4);
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(-40., 0.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!((e.view.zoom.pan[0] - 0.35).abs() < 1e-4);
}

/// With a brush open the wheel sizes the brush, as before, and doesn't pan;
/// holding Space for the Hand tool, it pans.
#[test]
fn with_a_brush_open_a_scroll_sizes_it_and_space_scroll_pans() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.zoom.set(1.);
    e.view.set_tool(Tool::Remove);
    let brush = e.view.retouch.brush.size;
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(0., 80.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!(e.view.retouch.brush.size > brush);
    assert_eq!(e.view.zoom.pan, [0.5, 0.5]);
    let space = |pressed| egui::Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    viewport_frame(&ctx, &mut e, size, vec![space(true)]);
    let brush = e.view.retouch.brush.size;
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(0., 40.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!(
        (e.view.zoom.pan[1] - 0.4).abs() < 1e-4,
        "{:?}",
        e.view.zoom.pan
    );
    assert_eq!(e.view.retouch.brush.size, brush);
}

/// A pinch zooms about the pointer, keeping the point of the photo under it
/// where it is; pinching back out goes on past Fit, to see the photo small,
/// as far as the slider goes.
#[test]
fn a_pinch_zooms_about_the_pointer_and_out_past_fit() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    // Fitted, the 400-pixel photo is 200 points across: 50% fits.
    let at = Pos2::new(50., 100.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(at)]);
    let recipe = e.core.document.edit.recipe().clone();
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(2.)]);
    assert!(e.view.zoom.on);
    assert!(
        (e.view.zoom.level - 1.).abs() < 1e-4,
        "{}",
        e.view.zoom.level
    );
    // A quarter of the way across, under the pointer, at 400 points across:
    // the photo's left edge 100 points left of it, its centre 150 points left
    // of the view's.
    viewport_frame(&ctx, &mut e, size, vec![]);
    let shown = e.view.shown_rect.unwrap();
    assert!((shown.left() - -50.).abs() < 0.5, "{shown:?}");
    assert!((shown.center().y - 100.).abs() < 0.5, "{shown:?}");
    assert_eq!(&recipe, e.core.document.edit.recipe());
    // Far closer than the slider goes stops where it stops.
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(1000.)]);
    assert!(
        (e.view.zoom.level - 16.).abs() < 1e-3,
        "{}",
        e.view.zoom.level
    );
    // Pinched out past Fit, the photo goes on shrinking, to 6.25%.
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(0.001)]);
    assert!(e.view.zoom.on);
    assert!(
        (e.view.zoom.level - 1. / 16.).abs() < 1e-4,
        "{}",
        e.view.zoom.level
    );
    viewport_frame(&ctx, &mut e, size, vec![]);
    e.set_zoom(0.);
    assert!(!e.view.zoom.on);
    let_scroll_settle(&ctx, &mut e, size);
    // Fitted, a pinch out shrinks it from there.
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(0.5)]);
    assert!(e.view.zoom.on);
    assert!(
        (e.view.zoom.level - 0.25).abs() < 1e-4,
        "{}",
        e.view.zoom.level
    );
}

/// One notch of a mouse wheel over the viewport, up (`notches` positive) or
/// down, with `modifiers` held.
fn wheel_notches(notches: f32, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0., notches),
        phase: egui::TouchPhase::Move,
        modifiers,
    }
}

/// Ctrl+wheel (Cmd+wheel on a Mac) zooms about the pointer as a pinch does,
/// as Lightroom's Ctrl+wheel does in the Loupe. It is also what a Windows
/// precision touchpad sends for a pinch. Wheeling back down goes back out.
#[test]
fn command_wheel_zooms_about_the_pointer() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    // Fitted, the 400-pixel photo is 200 points across: 50% fits.
    let at = Pos2::new(50., 100.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(at)]);
    let recipe = e.core.document.edit.recipe().clone();
    let command = egui::Modifiers::COMMAND;
    viewport_frame_holding(
        &ctx,
        &mut e,
        size,
        vec![wheel_notches(2., command)],
        command,
    );
    let_scroll_settle(&ctx, &mut e, size);
    assert!(e.view.zoom.on);
    let level = e.view.zoom.level;
    assert!(level > 0.6 && level < 1.2, "{level}");
    // The point a quarter of the way across stays under the pointer, give or
    // take the pixel each of the wheel's small steps snaps to.
    let shown = e.view.shown_rect.unwrap();
    assert!(
        (shown.left() + shown.width() / 4. - at.x).abs() < 1.5,
        "{shown:?}"
    );
    assert!((shown.center().y - at.y).abs() < 1.5, "{shown:?}");
    // Wheeled back down by as much, it is back at Fit.
    viewport_frame_holding(
        &ctx,
        &mut e,
        size,
        vec![wheel_notches(-2., command)],
        command,
    );
    let_scroll_settle(&ctx, &mut e, size);
    assert!(
        (e.view.zoom.level - 0.5).abs() < 0.02,
        "{}",
        e.view.zoom.level
    );
    assert_eq!(&recipe, e.core.document.edit.recipe());
}

/// With a brush open, the plain wheel sizes it but Ctrl/Cmd+wheel zooms and
/// leaves the brush as it was.
#[test]
fn with_a_brush_open_command_wheel_zooms_and_leaves_the_brush() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.set_tool(Tool::Remove);
    let brush = e.view.retouch.brush.size;
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    let command = egui::Modifiers::COMMAND;
    viewport_frame_holding(
        &ctx,
        &mut e,
        size,
        vec![wheel_notches(2., command)],
        command,
    );
    let_scroll_settle(&ctx, &mut e, size);
    assert!(e.view.zoom.on);
    assert!(e.view.zoom.level > 0.6, "{}", e.view.zoom.level);
    assert_eq!(e.view.retouch.brush.size, brush);
    assert!(e.view.is(Tool::Remove));
}

/// In Crop, which needs the whole photo in view, a pinch zooms nothing.
#[test]
fn a_pinch_leaves_crop_open() {
    use crate::app::develop::state::Tool;
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.set_tool(Tool::Crop);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(2.)]);
    assert!(!e.view.zoom.on);
    assert!(e.view.is(Tool::Crop));
}

/// A pinch while the zoom still glides to a new level starts from the level
/// shown: pinching in as it glides out to Fit zooms in from there, never out.
#[test]
fn a_pinch_mid_glide_starts_from_the_level_shown() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.zoom.set(4.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    let_scroll_settle(&ctx, &mut e, size);
    e.set_zoom(0.);
    // Two frames into the glide out, from 400% towards Fit's 50%.
    viewport_frame(&ctx, &mut e, size, vec![]);
    viewport_frame(&ctx, &mut e, size, vec![]);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(1.1)]);
    // Where the photo was drawn in the frame the pinch came in.
    let shown = e.view.shown_rect.unwrap().width() / 400.;
    assert!(shown > 1., "{shown}");
    assert!(e.view.zoom.on);
    assert!(
        (e.view.zoom.level - shown * 1.1).abs() < 0.02 * shown,
        "{} from {shown}",
        e.view.zoom.level
    );
}

/// A pinch while the zoom glides back up to Fit from below it follows the
/// fingers from the level shown, out or in, rather than leaving the glide on.
#[test]
fn a_pinch_gliding_up_to_fit_from_below_follows_the_fingers() {
    for factor in [0.9, 1.1] {
        let ctx = egui::Context::default();
        let mut e = editor_in_develop(&ctx);
        let size = Vec2::splat(200.);
        viewport_frame(
            &ctx,
            &mut e,
            size,
            vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
        );
        // 25%, below Fit's 50%.
        e.set_zoom_transient(0.25, Some(0.5));
        let_scroll_settle(&ctx, &mut e, size);
        e.set_zoom(0.);
        viewport_frame(&ctx, &mut e, size, vec![]);
        viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(factor)]);
        let shown = e.view.shown_rect.unwrap().width() / 400.;
        assert!(shown < 0.5, "{shown}");
        assert!(e.view.zoom.on, "{factor}");
        assert!(
            (e.view.zoom.level - shown * factor).abs() < 0.02 * shown,
            "{} from {shown} by {factor}",
            e.view.zoom.level
        );
    }
}

/// Pinching out while the zoom glides down to Fit follows the fingers at
/// once, from the level shown, instead of leaving the glide to finish.
#[test]
fn a_pinch_out_gliding_down_to_fit_follows_at_once() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    e.set_zoom(2.);
    let_scroll_settle(&ctx, &mut e, size);
    e.set_zoom(0.);
    viewport_frame(&ctx, &mut e, size, vec![]);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(0.2)]);
    assert!(e.view.zoom_anim.is_none());
    let shown = e.view.shown_rect.unwrap().width() / 400.;
    assert!(shown > 0.5, "{shown}");
    assert!(
        (e.view.zoom.level - shown * 0.2).abs() < 0.02 * shown,
        "{} from {shown}",
        e.view.zoom.level
    );
}

/// At the closest or farthest level, a pinch toward it in the first frame of
/// a glide away keeps the photo there instead of letting the glide go on.
#[test]
fn a_pinch_at_a_limit_stops_a_glide_just_begun() {
    // At 1600%, gliding out to 200%, pinched in.
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    e.set_zoom(16.);
    let_scroll_settle(&ctx, &mut e, size);
    e.set_zoom(2.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(1.1)]);
    assert!(e.view.zoom_anim.is_none());
    assert!(
        (e.view.zoom.level - 16.).abs() < 1e-3,
        "{}",
        e.view.zoom.level
    );
    // At 6.25%, below Fit's 50%, gliding back to Fit, pinched out.
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    e.set_zoom_transient(1. / 16., Some(0.5));
    let_scroll_settle(&ctx, &mut e, size);
    e.set_zoom(0.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(0.9)]);
    assert!(e.view.zoom_anim.is_none());
    assert!(e.view.zoom.on);
    assert!(
        (e.view.zoom.level - 1. / 16.).abs() < 1e-4,
        "{}",
        e.view.zoom.level
    );
}

/// While a pinch goes on, the photo already drawn is scaled rather than a
/// render started (and cancelled) every frame; the render for the level it
/// ends at starts once the fingers rest.
#[test]
fn a_pinch_renders_once_the_fingers_rest() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    e.set_zoom(1.);
    let_scroll_settle(&ctx, &mut e, size);
    let rendered = e.preview.last_region;
    assert!(rendered.is_some());
    for _ in 0..3 {
        viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(1.2)]);
        assert_eq!(e.preview.last_region, rendered);
    }
    assert_ne!(e.region(), rendered);
    let_scroll_settle(&ctx, &mut e, size);
    assert_eq!(e.preview.last_region, e.region());
}

/// A frame drawn before a pinch's render is due, as egui's delayed repaint
/// may draw one a little early, asks for another, so the render never waits
/// for input that may not come.
#[test]
fn a_frame_before_a_pinchs_render_asks_for_another() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    let frame_at = |e: &mut Editor, time: f64, events: Vec<egui::Event>| {
        let mut causes = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                causes = ui.ctx().repaint_causes();
                e.reference_and_viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        causes
    };
    frame_at(
        &mut e,
        1.,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    e.set_zoom(1.);
    for i in 0..120 {
        frame_at(&mut e, 1. + f64::from(i) / 60., vec![]);
    }
    frame_at(&mut e, 4., vec![egui::Event::Zoom(1.2)]);
    let due = e.view.pinch_render.unwrap();
    // Woken a little early: not rendered yet, and another frame asked for.
    frame_at(&mut e, due - 0.02, vec![]);
    assert!(e.view.pinch_render.is_some());
    let causes = frame_at(&mut e, due - 0.01, vec![]);
    assert!(
        causes.iter().any(|c| c.file.ends_with("viewport.rs")),
        "{causes:?}"
    );
}

/// With Masking open on a non-brush component (such as a Linear Gradient),
/// scrolling pans the zoomed-in photo; once a brush component is selected,
/// scrolling sizes the brush instead unless Space holds the Hand tool.
#[test]
fn a_scroll_pans_with_a_non_brush_mask_open_and_sizes_when_a_brush_is_shown() {
    use crate::app::develop::state::Tool;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    e.view.zoom.set(1.);
    e.view.set_tool(Tool::Mask);
    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
        components: vec![
            MaskComponent::new(MaskShape::Linear {
                from: [0.2, 0.2],
                to: [0.8, 0.8],
            }),
            MaskComponent::new(MaskShape::Brush {
                strokes: Vec::new(),
            }),
        ],
        ..Default::default()
    }];
    e.select_mask(Some(0), Some(0));
    assert!(!e.mask_brush_shown());
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    let_scroll_settle(&ctx, &mut e, size);
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(40., 0.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!(
        (e.view.zoom.pan[0] - 0.4).abs() < 1e-4,
        "non-brush mask should pan: {:?}",
        e.view.zoom.pan
    );
    // Switching to the brush component gives scroll back to brush sizing.
    e.select_mask(Some(0), Some(1));
    assert!(e.mask_brush_shown());
    let brush = e.view.masking.brushes[0].size;
    let pan = e.view.zoom.pan;
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(0., 80.))]);
    let_scroll_settle(&ctx, &mut e, size);
    assert!(e.view.masking.brushes[0].size > brush);
    assert_eq!(e.view.zoom.pan, pan);
}

/// Clicking the photo to return to Fit while a pinch render is pending clears
/// the pending timer so sides and HDR are not held back and the render is not
/// scheduled a second time when the timer would have fired.
#[test]
fn a_click_to_fit_while_pinch_render_waits_clears_the_timer() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    let at = Pos2::new(100., 100.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(at)]);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(2.)]);
    assert!(e.view.zoom.on);
    assert!(e.view.pinch_render.is_some());
    viewport_frame(&ctx, &mut e, size, vec![primary(at, true)]);
    viewport_frame(&ctx, &mut e, size, vec![primary(at, false)]);
    assert!(!e.view.zoom.on);
    assert!(e.view.pinch_render.is_none());
}

/// Pinching and scrolling cancel an active minimap glide (even when pan stays
/// clamped at the same value) and ignore input while a pointer button is down.
#[test]
fn scroll_and_pinch_end_minimap_glide_and_ignore_active_pointer_press() {
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let size = Vec2::splat(200.);
    let at = Pos2::new(100., 100.);
    e.view.zoom.set(1.);
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::PointerMoved(at)]);
    let_scroll_settle(&ctx, &mut e, size);
    // Start a minimap glide away from centre, then pinch at the centre so pan
    // stays at [0.5, 0.5]: the glide must still end.
    e.inspect([0.75, 0.75]);
    assert!(e.view.glide.is_some());
    viewport_frame(&ctx, &mut e, size, vec![egui::Event::Zoom(1.5)]);
    assert!(e.view.glide.is_none());
    // While a pointer button is held down, neither scroll nor pinch changes zoom or pan.
    let_scroll_settle(&ctx, &mut e, size);
    let zoom_before = e.view.zoom;
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![
            primary(at, true),
            swipe(Vec2::new(40., 0.)),
            egui::Event::Zoom(1.5),
        ],
    );
    assert_eq!(e.view.zoom.level, zoom_before.level);
    assert_eq!(e.view.zoom.pan, zoom_before.pan);
}

/// Scrolling while a zoom-in ease is still growing the photo clamps against
/// the destination size rather than the in-between rect, so an axis that has
/// not yet grown past the viewport is not recentered.
#[test]
fn scrolling_mid_zoom_ease_does_not_recenter_the_other_axis() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    let (_, image) = photo_of(600, 300, false);
    e.core.document.set_image(image);
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([300, 150], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let size = Vec2::splat(200.);
    let frame_at = |e: &mut Editor, time: f64, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| e.reference_and_viewport_ui(ui),
        );
        output.textures_delta.clear();
    };
    frame_at(
        &mut e,
        1.,
        vec![egui::Event::PointerMoved(Pos2::new(100., 100.))],
    );
    // Target is 600×300 (overflows both axes of 200×200; vertical pan range is
    // [1/3, 2/3]), panned vertically near the bottom edge.
    e.view.zoom.pan = [0.5, 0.65];
    e.set_zoom(1.);
    // Start the ease at t = 1.02 (from Fit 200×100 toward 600×300).
    frame_at(&mut e, 1.02, vec![]);
    // Slightly into the ease: width > 200 (zoomed_in) while height is still < 200.
    frame_at(&mut e, 1.04, vec![swipe(Vec2::new(10., 0.))]);
    let shown = e.view.shown_rect.unwrap();
    assert!(shown.width() > 200.5 && shown.height() < 200., "{shown:?}");
    assert!(
        e.view.zoom.pan[0] < 0.5,
        "horizontal scroll should apply mid-ease: {:?}",
        e.view.zoom.pan
    );
    assert!(
        (e.view.zoom.pan[1] - 0.65).abs() < 1e-4,
        "vertical pan should stay at 0.65: {:?}",
        e.view.zoom.pan
    );
}

/// In Side-by-Side Before/After where Before's own Transform makes it smaller
/// than the edit, scrolling over Before clamps against the edit's size rather
/// than recentering the edit on an axis where Before fits.
#[test]
fn scrolling_over_a_smaller_before_pane_does_not_recenter_the_edit() {
    use crate::app::develop::before_after::{Axis, Compare};
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let mut before = crate::model::recipe::Recipe {
        constrain_crop: true,
        ..Default::default()
    };
    before.transform.scale = 0.4;
    e.set_before(before);
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    let size = Vec2::new(400., 200.);
    // At 100%: edit is 400×400 (overflows 196×180 pane on both axes),
    // while Before is 160×160 (fits inside its pane on both axes).
    e.view.zoom.set(1.);
    e.view.zoom.pan = [0.7, 0.7];
    // Hover over Before's pane on the left half.
    let on_before = Pos2::new(100., 110.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(on_before)],
    );
    let_scroll_settle(&ctx, &mut e, size);
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(16., 0.))]);
    let_scroll_settle(&ctx, &mut e, size);
    // Vertical pan stays at 0.7 (not recentered to 0.5), and horizontal pan moves by 16/160 = 0.1.
    assert!(
        (e.view.zoom.pan[1] - 0.7).abs() < 1e-4,
        "edit vertical pan should not recenter: {:?}",
        e.view.zoom.pan
    );
    assert!(
        (e.view.zoom.pan[0] - 0.6).abs() < 1e-3,
        "horizontal pan should follow Before's scale: {:?}",
        e.view.zoom.pan
    );
}

/// Conversely, when the edit's Transform makes it smaller than Before,
/// scrolling over Before still reaches Before's own edges.
#[test]
fn scrolling_over_a_larger_before_pane_reaches_its_edges() {
    use crate::app::develop::before_after::{Axis, Compare};
    let ctx = egui::Context::default();
    let mut e = editor_in_develop(&ctx);
    let edit = e.core.document.edit.setup_mut();
    edit.constrain_crop = true;
    edit.transform.scale = 0.4;
    e.set_before(crate::model::recipe::Recipe::default());
    e.view.compare = Compare::SideBySide(Axis::LeftRight);
    let size = Vec2::new(400., 200.);
    // At 200%: edit is 320×320 (pan range [0.306, 0.694] in 196×180 pane),
    // while Before is 800×800 (pan range [0.1225, 0.8775]).
    e.view.zoom.set(2.);
    let on_before = Pos2::new(100., 110.);
    viewport_frame(
        &ctx,
        &mut e,
        size,
        vec![egui::Event::PointerMoved(on_before)],
    );
    let_scroll_settle(&ctx, &mut e, size);
    viewport_frame(&ctx, &mut e, size, vec![swipe(Vec2::new(1000., 0.))]);
    let_scroll_settle(&ctx, &mut e, size);
    // Reaches Before's left edge (196 / 800 / 2 = 0.1225), past the edit's 0.306 clamp.
    assert!(
        (e.view.zoom.pan[0] - 196. / 800. / 2.).abs() < 1e-3,
        "Before should reach its own left edge: {:?}",
        e.view.zoom.pan
    );
}

/// While the RAW decodes, Develop shows the camera's JPEG; the parked loupe
/// shows that JPEG enlarged in its glass, standing in for the photo as the
/// stored preview does, rather than an empty glass until the decode lands.
#[test]
fn the_parked_loupe_enlarges_the_camera_jpeg_while_the_raw_decodes() -> anyhow::Result<()> {
    let (_directory, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.ARW"])?;
    let ctx = e.context.clone();
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    let (load, _) = e.core.document.start_load();
    e.core.document.metadata = Some(Metadata {
        width: 6000,
        height: 4000,
        wb: [1.; 3],
        ..Default::default()
    });
    e.core
        .tx
        .send(crate::app::worker::Event::Embedded {
            id: load,
            image: image::RgbImage::new(150, 100),
        })
        .unwrap();
    e.events(&ctx);
    assert!(e.preview.embedded);
    assert!(e.core.document.largest().is_none(), "still decoding");
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Parked);
    e.view.magnifier.note_size([6000, 4000]);
    e.toggle_magnifier();
    let jpeg = e.preview.texture.as_ref().unwrap().id();
    // The JPEG cut to the round glass: a mesh of more than a rectangle's
    // four corners. Over two frames, as the loupe reads its place from the
    // frame before.
    let mut in_glass = false;
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.))),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        in_glass = output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::epaint::Shape::Mesh(mesh)
                if mesh.texture_id == jpeg && mesh.vertices.len() > 4)
        });
    }
    assert!(in_glass, "the camera JPEG, enlarged in the glass");
    Ok(())
}

/// The bar shows for a slow render beside a photo that has no picture yet, too.
#[test]
fn the_bar_shows_before_the_photo_has_a_picture() {
    let ctx = egui::Context::default();
    // Not decoded yet, so that no render of its own starts and stops the reference's.
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
    assert!(e.preview.texture.is_none());
    e.preview.note_start();
    e.preview.reference.task.start();
    let accent = crate::app::ui::theme::palette(&ctx).edited_dot();
    let bars = |e: &mut crate::app::Editor, time: f64| {
        let size = egui::vec2(400., 300.);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            e.viewport_ui(ui);
        });
        output.textures_delta.clear();
        let shapes = output.shapes.iter();
        shapes
            .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == accent))
            .count()
    };
    assert_eq!(bars(&mut e, 1.), 0, "it has only just started");
    assert_eq!(bars(&mut e, 1.3), 1);
    assert!(e.preview.reference.task.is_running() && !e.preview.task.is_running());
}

/// The bar that says a render is running shows only while one runs, after a moment, and
/// only with reduced previews off (Preferences > General > Develop), when nothing else
/// shows that the edit is on its way.
#[test]
fn a_bar_says_a_slow_render_is_running_without_reduced_previews() {
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let bar = |e: &mut crate::app::Editor, time: f64| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 300.),
            )),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let view = ui.max_rect();
            e.render_progress_ui(ui, view);
        });
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, egui::Shape::Rect(_)))
            .count()
    };
    assert_eq!(bar(&mut e, 1.), 0, "no render runs");
    e.preview.start(false, Default::default());
    assert_eq!(bar(&mut e, 2.), 0, "it has only just started");
    assert_eq!(bar(&mut e, 2.1), 0);
    assert_eq!(bar(&mut e, 2.3), 2, "the track and its moving part");
    // The next change's render takes over without a gap: the bar stays.
    e.preview.start(true, Default::default());
    assert_eq!(bar(&mut e, 2.4), 2);
    e.core.session.draft_previews = true;
    assert_eq!(bar(&mut e, 2.5), 0, "a reduced preview shows instead");
    e.core.session.draft_previews = false;
    assert_eq!(bar(&mut e, 2.6), 0, "counted from here again");
    e.preview.task.invalidate();
    assert_eq!(bar(&mut e, 3.), 0);
    assert_eq!(e.preview.busy_since, None);

    // The viewport can be hidden when a render finishes or a photo changes.
    // No idle frame draws the bar between these jobs.
    let (id, _) = e.preview.start(false, Default::default());
    assert_eq!(bar(&mut e, 4.), 0);
    assert_eq!(bar(&mut e, 4.3), 2);
    e.preview.task.finish(id);
    e.preview.start(true, Default::default());
    assert_eq!(bar(&mut e, 5.), 0, "a fresh edit gets its own delay");
    assert_eq!(bar(&mut e, 5.3), 2);
    e.preview.clear_document();
    let (id, _) = e.preview.start(false, Default::default());
    assert_eq!(bar(&mut e, 6.), 0, "the next photo gets its own delay");
    e.preview.task.finish(id);

    // What shows with the edit renders after it, and can be slow where the edit isn't.
    let mut time = 10.;
    for pane in 0..4 {
        fn task(e: &mut crate::app::Editor, pane: usize) -> &mut crate::app::task::Task {
            match pane {
                0 => &mut e.preview.before.task,
                1 => &mut e.preview.reference.task,
                2 => &mut e.preview.magnifier.task,
                _ => &mut e.preview.before_magnifier.task,
            }
        }
        e.preview.note_start();
        let (id, _) = task(&mut e, pane).start();
        assert_eq!(bar(&mut e, time), 0, "pane {pane}");
        assert_eq!(bar(&mut e, time + 0.3), 2, "pane {pane}");
        // Quick renders one after another, as a moving lens asks for, are no wait.
        task(&mut e, pane).finish(id);
        e.preview.note_start();
        let (id, _) = task(&mut e, pane).start();
        assert_eq!(bar(&mut e, time + 0.6), 0, "pane {pane}");
        task(&mut e, pane).finish(id);
        assert_eq!(bar(&mut e, time + 0.9), 0, "pane {pane}");
        time += 1.;
    }
}

/// The bar over a photo whose next render is under way, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_the_render_progress_bar() {
    crate::app::ui::shots::shot(
        "develop-render-progress",
        egui::Vec2::new(900., 600.),
        |e, ctx| {
            let (width, height) = (720, 480);
            let pixels = (0..width * height)
                .flat_map(|i| [(i % width * 255 / width) as u8, 120, 170])
                .collect::<Vec<_>>();
            e.core.module = Module::Develop;
            e.core.document.set_image(crate::app::testing::blue_image());
            e.set_pixels(
                ctx,
                false,
                [width as u32, height as u32],
                &pixels,
                None,
                None,
            );
            e.preview.task.start();
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 880., |ui| {
                ui.set_height(580.);
                e.viewport_ui(ui);
            });
        },
    );
}
