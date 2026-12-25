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
    e.core.panels.edit_category = crate::model::panels::EditCategory::Detail;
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
    e.core.panels.edit_category = crate::model::panels::EditCategory::Detail;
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
            filter_notices: Vec::new(),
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
            filter_notices: Vec::new(),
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

#[test]
fn ai_upscale_mutual_exclusion_and_alignment_in_accesskit() {
    use crate::app::develop::panels::inspector::ai_denoise::DISABLED_BY_AI_UPSCALE;
    use crate::app::develop::panels::inspector::ai_upscale::DISABLED_BY_AI_DENOISE;
    use egui::accesskit::Role;

    let ctx = egui::Context::default();
    let mut e = community_editor(&ctx, "X-T20", false);
    e.core.panels.edit_category = crate::model::panels::EditCategory::Detail;
    // 1. Default: both switches enabled and aligned on their left edge.
    let tree = frame(&ctx, &mut e, egui::Modifiers::NONE, vec![]);
    let find_checkbox = |t: &egui::accesskit::TreeUpdate, name: &str| {
        t.nodes
            .iter()
            .find(|(_, n)| n.role() == Role::CheckBox && n.label() == Some(name))
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| panic!("checkbox {name:?} not found"))
    };
    let denoise_box = find_checkbox(&tree, "AI Denoise");
    let upscale_box = find_checkbox(&tree, "AI Upscale");
    assert!(!denoise_box.is_disabled());
    assert!(!upscale_box.is_disabled());
    let db = denoise_box.bounds().expect("AI Denoise bounds");
    let ub = upscale_box.bounds().expect("AI Upscale bounds");
    assert!(
        (db.x0 - ub.x0).abs() <= 1.0,
        "AI Denoise ({:.1}) and AI Upscale ({:.1}) checkboxes must align on left edge",
        db.x0,
        ub.x0
    );
    assert!(
        ub.x1 <= 320.0,
        "AI Upscale checkbox must stay inside 320pt panel: {ub:?}"
    );

    // 2. Enabling AI Upscale leaves Sharpening & Color NR untouched, disables AI Denoise,
    //    and displays the inline mutual-exclusion note.
    let color_before = e.core.document.edit.recipe().noise_chroma;
    let sharp_before = e.core.document.edit.recipe().sharpening;
    e.change_edit(None, |r| r.switch_ai_upscale(true));
    assert_eq!(e.core.document.edit.recipe().noise_chroma, color_before);
    assert_eq!(e.core.document.edit.recipe().sharpening, sharp_before);
    let (steps, _) = e.core.document.edit.history().steps();
    let last_step = steps.last().expect("history step").step();
    assert_eq!(last_step.name, "AI Upscale");
    assert_eq!(last_step.value, "On");
    let find_note = |t: &egui::accesskit::TreeUpdate, text: &str| {
        t.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(text) || n.value() == Some(text))
            .map(|(_, n)| n.clone())
    };
    let tree = frame(&ctx, &mut e, egui::Modifiers::NONE, vec![]);
    let denoise_disabled = find_checkbox(&tree, "AI Denoise");
    assert!(denoise_disabled.is_disabled());
    assert!(!find_checkbox(&tree, "AI Upscale").is_disabled());
    let denoise_note = find_note(&tree, DISABLED_BY_AI_UPSCALE).unwrap_or_else(|| {
        panic!("expected inline mutual exclusion note {DISABLED_BY_AI_UPSCALE:?}")
    });
    let dnb = denoise_note.bounds().expect("AI Denoise note bounds");
    assert!(
        dnb.y0 >= denoise_disabled.bounds().unwrap().y1 && dnb.x1 <= 320.0,
        "AI Denoise note must sit under its checkbox within panel width: {dnb:?}"
    );

    // 3. Switching to AI Denoise clears AI Upscale, disables AI Upscale, and shows its note.
    e.change_edit(None, |r| r.switch_ai_denoise(true));
    assert!(!e.core.document.edit.recipe().ai_upscale.enabled);
    let tree = frame(&ctx, &mut e, egui::Modifiers::NONE, vec![]);
    assert!(!find_checkbox(&tree, "AI Denoise").is_disabled());
    let upscale_disabled = find_checkbox(&tree, "AI Upscale");
    assert!(upscale_disabled.is_disabled());
    let upscale_note = find_note(&tree, DISABLED_BY_AI_DENOISE).unwrap_or_else(|| {
        panic!("expected inline mutual exclusion note {DISABLED_BY_AI_DENOISE:?}")
    });
    let unb = upscale_note.bounds().expect("AI Upscale note bounds");
    assert!(
        unb.y0 >= upscale_disabled.bounds().unwrap().y1 && unb.x1 <= 320.0,
        "AI Upscale note must sit under its checkbox within panel width: {unb:?}"
    );
}

#[test]
fn shots_detail_ai_upscale_states() {
    use crate::ai_upscale::State as UpscaleState;
    use crate::app::develop::panels::inspector::{ai_denoise, ai_upscale};
    use crate::app::ui::shots;

    let draw_ai_sections = |editor: &mut Editor,
                            ctx: &egui::Context,
                            ai_view: &ai_denoise::View,
                            upscale_view: &ai_upscale::View| {
        shots::panel(ctx, 304., |ui| {
            let mut r = editor.core.document.edit.recipe().clone();
            let mut step = crate::app::develop::step_name::StepName::default();
            ui.push_id("ai-denoise", |ui| {
                let _ = ai_denoise::controls(ui, &mut step, &mut r, ai_view);
            });
            ui.push_id("ai-upscale", |ui| {
                let _ = ai_upscale::controls(ui, &mut r, upscale_view);
            });
        });
    };

    let default_ai = || ai_denoise::View {
        installed: true,
        progress: None,
        install_failure: None,
        megabytes: crate::ai_denoise::pack::megabytes(),
        status: None,
        unavailable: None,
    };

    // 0. Full Detail panel context showing Sharpening, NR, AI Denoise, and AI Upscale together
    shots::shot(
        "detail-ai-upscale-full-panel",
        egui::vec2(320., 1160.),
        |_, _| {},
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: None,
                allow_disable: false,
            };
            shots::panel(ctx, 304., |ui| {
                crate::app::ui::widgets::set_section_open(ui, "Detail", true);
                let mut r = e.core.document.edit.recipe().clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                let _ = super::show(ui, &mut step, &mut r, &mut e.view, &default_ai(), &uv);
            });
        },
    );

    // 1. Default off
    shots::shot(
        "detail-ai-upscale-default",
        egui::vec2(320., 320.),
        |_, _| {},
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 2. AI Upscale on, model not installed (disables AI Denoise + shows download band)
    shots::shot(
        "detail-ai-upscale-not-installed",
        egui::vec2(320., 680.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_upscale(true));
        },
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: false,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 3. AI Upscale on, installing model progress
    shots::shot(
        "detail-ai-upscale-installing",
        egui::vec2(320., 680.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_upscale(true));
        },
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: false,
                progress: Some((900_000, 1_700_000)),
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 4. AI Upscale on, running 42%
    shots::shot(
        "detail-ai-upscale-running",
        egui::vec2(320., 380.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_upscale(true));
        },
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: Some(UpscaleState::Running(0.42)),
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 5. AI Upscale on, ready
    shots::shot(
        "detail-ai-upscale-ready",
        egui::vec2(320., 380.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_upscale(true));
        },
        |e, ctx| {
            let dummy = std::sync::Arc::new(crate::camera_data::CameraImage {
                width: 2,
                height: 2,
                recovered: std::sync::OnceLock::new(),
                pixels: vec![[0.2; 3]; 4].into(),
                metadata: Default::default(),
                fast: false,
                scale_factor: 1.0,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            });
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: Some(UpscaleState::Ready(crate::develop::AiSource::upscale(
                    dummy,
                ))),
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 6. AI Upscale on, failed
    shots::shot(
        "detail-ai-upscale-failed",
        egui::vec2(320., 400.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_upscale(true));
        },
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: Some(UpscaleState::Failed(
                    "ONNX Runtime failed to initialize.".into(),
                )),
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 7. AI Denoise on (disables AI Upscale with mutual exclusion note)
    shots::shot(
        "detail-ai-upscale-disabled-by-denoise",
        egui::vec2(320., 380.),
        |e, _| {
            e.change_edit(None, |r| r.switch_ai_denoise(true));
        },
        |e, ctx| {
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: None,
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );

    // 8. Offline editable preview (both unavailable)
    shots::shot(
        "detail-ai-upscale-offline",
        egui::vec2(320., 360.),
        |_, _| {},
        |e, ctx| {
            let av = ai_denoise::View {
                unavailable: Some(crate::app::develop::ai_denoise::CONNECT_FOR_AI_DENOISE),
                ..default_ai()
            };
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: Some(crate::app::develop::ai_upscale::OFFLINE_FOR_AI_UPSCALE.into()),
                allow_disable: false,
            };
            draw_ai_sections(e, ctx, &av, &uv);
        },
    );

    // 9. Oversized photo refused (> 65 MP)
    shots::shot(
        "detail-ai-upscale-oversized",
        egui::vec2(320., 360.),
        |_, _| {},
        |e, ctx| {
            let err = rawmakase_decode::ai::upscale::check_limits(10_000, 7_000)
                .unwrap_err()
                .to_string();
            let uv = ai_upscale::View {
                installed: true,
                progress: None,
                install_failure: None,
                megabytes: crate::ai_upscale::pack::megabytes(),
                status: None,
                unavailable: Some(err),
                allow_disable: true,
            };
            draw_ai_sections(e, ctx, &default_ai(), &uv);
        },
    );
}

#[test]
fn oversized_photo_allows_unchecking_pasted_ai_upscale() {
    use crate::app::develop::panels::inspector::{ai_denoise, ai_upscale};
    use crate::app::ui::shots;

    let err = rawmakase_decode::ai::upscale::check_limits(10_000, 7_000)
        .unwrap_err()
        .to_string();
    let base_ai = ai_denoise::View {
        installed: true,
        progress: None,
        install_failure: None,
        megabytes: 10,
        status: None,
        unavailable: None,
    };

    // Pasted AI Upscale enabled on an oversized photo: checkbox stays enabled so
    // the user can turn it off without resetting the whole Detail panel.
    let uv_oversized = ai_upscale::View {
        installed: true,
        progress: None,
        install_failure: None,
        megabytes: crate::ai_upscale::pack::megabytes(),
        status: None,
        unavailable: Some(err),
        allow_disable: true,
    };
    let check_disabled = |enabled: bool, uv: &ai_upscale::View| {
        let mut r = crate::model::recipe::Recipe::default();
        r.ai_upscale.enabled = enabled;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320., 400.),
            )),
            ..Default::default()
        };
        let mut draw = || {
            let mut out = ctx.run_ui(input(), |ctx| {
                shots::panel(ctx, 304., |ui| {
                    let mut step = crate::app::develop::step_name::StepName::default();
                    ui.push_id("ai-denoise", |ui| {
                        let _ = ai_denoise::controls(ui, &mut step, &mut r, &base_ai);
                    });
                    ui.push_id("ai-upscale", |ui| {
                        let _ = ai_upscale::controls(ui, &mut r, uv);
                    });
                });
            });
            out.textures_delta.clear();
            out.platform_output.accesskit_update.expect("accesskit")
        };
        let _ = draw();
        let update = draw();
        update
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == egui::accesskit::Role::CheckBox && n.label() == Some("AI Upscale")
            })
            .expect("AI Upscale checkbox")
            .1
            .is_disabled()
    };

    assert!(
        !check_disabled(true, &uv_oversized),
        "already-enabled AI Upscale on an oversized photo must be uncheckable"
    );
    assert!(
        check_disabled(false, &uv_oversized),
        "unchecked AI Upscale on an oversized photo must remain disabled"
    );

    // Offline editable preview keeps AI Upscale disabled even when saved as enabled.
    let uv_offline = ai_upscale::View {
        unavailable: Some(crate::app::develop::ai_upscale::OFFLINE_FOR_AI_UPSCALE.into()),
        allow_disable: false,
        ..uv_oversized
    };
    assert!(
        check_disabled(true, &uv_offline),
        "offline editable preview keeps saved AI Upscale locked"
    );
}
