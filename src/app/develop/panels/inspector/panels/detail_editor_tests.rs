//! Editor tests of the Detail panel: the whole editor driven through its frames.
use crate::app::testing::{community_editor, labelled};
use crate::app::ui::widgets::{SLIDER_LABEL, SLIDER_ROW};
use crate::app::worker::Overlay;
use crate::app::*;
use crate::develop::sharpening::SharpeningPreview;

/// The Develop panels in a window tall enough to show the Detail panel, with
/// `modifiers` held, in a frame that draws Develop.
pub(in crate::app) fn frame(
    ctx: &egui::Context,
    e: &mut Editor,
    modifiers: egui::Modifiers,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320., 5000.),
            )),
            events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                .chain(events)
                .collect(),
            ..Default::default()
        },
        |ui| {
            e.ensure_aspect_read();
            egui::CentralPanel::default().show(ui, |ui| e.controls(ui));
            e.reconcile_view();
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}
/// A point on the rail of the slider whose value field is `field`: the rail
/// runs under the label row, which the field ends.
pub(in crate::app) fn on_rail(field: &egui::accesskit::Node) -> egui::Pos2 {
    let b = field.bounds().expect("placed");
    let top = b.y1 as f32 - SLIDER_LABEL;
    egui::pos2(
        b.x0 as f32 - 40.,
        top + SLIDER_LABEL + (SLIDER_ROW - SLIDER_LABEL) / 2.,
    )
}
pub(in crate::app) fn button(
    at: egui::Pos2,
    pressed: bool,
    modifiers: egui::Modifiers,
) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        },
    ]
}

/// As in Lightroom, a Sharpening slider held with Alt shows its grayscale view
/// in place of the photo; letting go, or holding it without Alt, shows the
/// photo again.
#[test]
fn a_sharpening_slider_held_with_alt_shows_its_view_while_held() {
    let ctx = egui::Context::default();
    let mut e = community_editor(&ctx, "X-T20", false);
    e.view.edit_tab = crate::app::develop::panels::inspector::EditTab::Detail;
    let alt = egui::Modifiers::ALT;
    let none = egui::Modifiers::NONE;
    let tree = frame(&ctx, &mut e, none, vec![]);
    let rail = |label| on_rail(labelled(&tree, label).unwrap_or_else(|| panic!("{label}")));
    let (masking, radius) = (rail("Masking"), rail("Radius"));

    frame(&ctx, &mut e, alt, button(masking, true, alt));
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Masking));
    // It lasts while the button stays down, each frame.
    frame(&ctx, &mut e, alt, vec![]);
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Masking));
    // A command between frames (a MIDI dial, a script's save) draws no slider
    // and keeps it.
    e.change_edit(None, |r| {
        r.exposure = 0.3;
    });
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Masking));
    frame(&ctx, &mut e, alt, vec![]);
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Masking));
    frame(&ctx, &mut e, alt, button(masking, false, alt));
    assert_eq!(e.overlay(), Overlay::None);

    frame(&ctx, &mut e, alt, button(radius, true, alt));
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Radius));
    // Alt let go mid-drag: the photo again.
    frame(&ctx, &mut e, none, vec![]);
    assert_eq!(e.overlay(), Overlay::None);
    frame(&ctx, &mut e, none, button(radius, false, none));

    frame(&ctx, &mut e, none, button(masking, true, none));
    assert_eq!(e.overlay(), Overlay::None, "no view without Alt");
    frame(&ctx, &mut e, none, button(masking, false, none));
}

/// The Library's Loupe draws a RAW through Develop's viewport, without the
/// Detail panel: a Sharpening view still held when Develop was left (E
/// pressed as Alt was let go, say) ends there, as Develop's other views do.
#[test]
fn the_loupe_never_shows_a_sharpening_view() -> anyhow::Result<()> {
    let (_d, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.library_host().unwrap().open_loupe();
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.set_loupe_tried(Some(ids[0]));
    e.core.module = Module::Library;
    e.view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(
        SharpeningPreview::Masking,
    ));
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200., 800.),
            )),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    assert_eq!(e.view.alt_view, None);
    assert_eq!(e.overlay(), Overlay::None);
    Ok(())
}

/// Losing window focus (e.g. Alt+Tab) ends the Sharpening view, and pressing a
/// non-primary mouse button with Alt does not open it.
#[test]
fn a_sharpening_view_ends_on_focus_loss_and_ignores_other_buttons() {
    let ctx = egui::Context::default();
    let mut e = community_editor(&ctx, "X-T20", false);
    e.view.edit_tab = crate::app::develop::panels::inspector::EditTab::Detail;
    let alt = egui::Modifiers::ALT;
    let none = egui::Modifiers::NONE;
    let tree = frame(&ctx, &mut e, none, vec![]);
    let masking = on_rail(labelled(&tree, "Masking").expect("Masking"));

    // Alt + right-click on the rail does not show the view.
    frame(
        &ctx,
        &mut e,
        alt,
        vec![
            egui::Event::PointerMoved(masking),
            egui::Event::PointerButton {
                pos: masking,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: alt,
            },
        ],
    );
    assert_eq!(e.overlay(), Overlay::None);
    frame(
        &ctx,
        &mut e,
        alt,
        vec![egui::Event::PointerButton {
            pos: masking,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: alt,
        }],
    );

    // Alt + primary button shows the view, and focus loss ends it even if no
    // release event arrives.
    frame(&ctx, &mut e, alt, button(masking, true, alt));
    assert_eq!(e.overlay(), Overlay::Sharpening(SharpeningPreview::Masking));
    frame(&ctx, &mut e, alt, vec![egui::Event::WindowFocused(false)]);
    assert_eq!(e.overlay(), Overlay::None);
}

/// Leaving Develop for the Library Grid or switching to another document clears
/// any held Sharpening view.
#[test]
fn leaving_develop_or_changing_document_clears_a_sharpening_view() {
    let ctx = egui::Context::default();
    let mut e = community_editor(&ctx, "X-T20", false);
    e.view.edit_tab = crate::app::develop::panels::inspector::EditTab::Detail;
    e.view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(
        SharpeningPreview::Masking,
    ));
    e.left_develop();
    assert_eq!(e.view.alt_view, None);

    e.view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(
        SharpeningPreview::Radius,
    ));
    e.view.clear_document();
    assert_eq!(e.view.alt_view, None);
}

/// A Sharpening view's render keeps the live edit's histogram, vectorscope
/// frame and readout samples untouched.
#[test]
fn a_sharpening_view_render_keeps_histogram_scope_and_samples() {
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let recipe = e.effective_recipe();
    let out = crate::rendered::Rendered {
        width: 4,
        height: 4,
        pixels: vec![[0.6, 0.4, 0.2]; 16],
    };
    e.show_rendered(&out, recipe.clone());
    let before_histogram = e.preview.histogram;
    let before_scope = crate::app::develop::vectorscope::Key::of_frame(
        e.preview.scope.as_ref().expect("scope frame"),
    );
    e.preview.samples_requested = true;
    let sample_pixels = image::RgbImage::from_pixel(4, 4, image::Rgb([150, 100, 50]));
    e.preview.keep_samples(false, Some(sample_pixels.clone()));
    e.preview.samples_recipe = Some(recipe);

    e.view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(
        SharpeningPreview::Masking,
    ));
    e.schedule();
    let id = e.preview.task.id();
    // Simulate the sharpening view's Fit render landing with empty/none
    // edit-derived measurements.
    e.core
        .tx
        .send(crate::app::worker::Event::Rendered {
            id,
            pane: crate::app::worker::Pane::After,
            preview: crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 4,
                    height: 4,
                    pixels: vec![[0.5, 0.5, 0.5]; 16],
                },
                display_rgb: vec![255; 4 * 4 * 3],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: crate::app::worker::RenderStage::Fit,
            status: String::new(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.histogram, before_histogram);
    assert!(
        e.preview
            .scope
            .as_ref()
            .is_some_and(|s| crate::app::develop::vectorscope::Key::of_frame(s) == before_scope),
        "vectorscope frame kept"
    );
    assert_eq!(e.preview.samples.as_ref(), Some(&sample_pixels));
}

/// A threshold view's render keeps the histogram live, as Lightroom does while a
/// slider is held with Alt: the renderer judges the photo from the render the view
/// shows. The vectorscope frame and readout samples, which it can't give, stay.
#[test]
fn a_threshold_view_render_keeps_the_histogram_live() {
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let recipe = e.effective_recipe();
    let out = crate::rendered::Rendered {
        width: 4,
        height: 4,
        pixels: vec![[0.6, 0.4, 0.2]; 16],
    };
    e.show_rendered(&out, recipe.clone());
    let before_scope = crate::app::develop::vectorscope::Key::of_frame(
        e.preview.scope.as_ref().expect("scope frame"),
    );
    e.preview.samples_requested = true;
    let sample_pixels = image::RgbImage::from_pixel(4, 4, image::Rgb([150, 100, 50]));
    e.preview.keep_samples(false, Some(sample_pixels.clone()));
    e.preview.samples_recipe = Some(recipe);

    e.view.alt_view = Some(crate::app::develop::state::AltView::Threshold(
        crate::rendered::ClipSide::Highlights,
    ));
    // Only the result sent here arrives: the renderer takes the job and holds it.
    crate::app::task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = crate::app::worker::holding(taken_tx, release);
    e.schedule();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(e.preview.task.id())
    );
    let id = e.preview.task.id();
    let mut held = crate::rendered::Histogram::EMPTY;
    held.add([1.; 3]);
    e.core
        .tx
        .send(crate::app::worker::Event::Rendered {
            id,
            pane: crate::app::worker::Pane::After,
            preview: crate::app::worker::PreviewSurface::CpuRgb8 {
                image: out.clone(),
                display_rgb: vec![255; 4 * 4 * 3],
                navigator: None,
            },
            histogram: Box::new(held),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: crate::app::worker::RenderStage::Fit,
            status: String::new(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.histogram, held, "the histogram counts on");
    assert!(
        e.preview
            .scope
            .as_ref()
            .is_some_and(|s| crate::app::develop::vectorscope::Key::of_frame(s) == before_scope),
        "vectorscope frame kept"
    );
    assert_eq!(e.preview.samples.as_ref(), Some(&sample_pixels));
}
