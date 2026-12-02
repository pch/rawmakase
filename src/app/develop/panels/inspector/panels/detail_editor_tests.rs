//! Editor tests of the Detail panel: the whole editor driven through its frames.
use crate::app::testing::{community_editor, labelled};
use crate::app::ui::widgets::{SLIDER_LABEL, SLIDER_ROW};
use crate::app::worker::Overlay;
use crate::app::*;
use crate::develop::sharpening::SharpeningPreview;

/// The Develop panels in a window tall enough to show the Detail panel, with
/// `modifiers` held, in a frame that draws Develop.
fn frame(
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
            let frame = e.begin_develop_frame();
            egui::CentralPanel::default().show(ui, |ui| e.controls(ui));
            e.finish_edit_frame(frame, ui.ctx());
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
fn on_rail(field: &egui::accesskit::Node) -> egui::Pos2 {
    let b = field.bounds().expect("placed");
    let top = b.y1 as f32 - SLIDER_LABEL;
    egui::pos2(
        b.x0 as f32 - 40.,
        top + SLIDER_LABEL + (SLIDER_ROW - SLIDER_LABEL) / 2.,
    )
}
fn button(at: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> Vec<egui::Event> {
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
    crate::app::testing::in_edit_frame(&ctx, &mut e, |e| {
        e.document.edit.recipe_mut().exposure = 0.3;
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
    e.library.as_mut().unwrap().select(Some(ids[0]));
    e.library.as_mut().unwrap().open_loupe();
    e.document.catalog_photo = Some(ids[0]);
    e.loupe_tried = Some(ids[0]);
    e.module = Module::Library;
    e.view.sharpening_preview = Some(SharpeningPreview::Masking);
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
    assert_eq!(e.view.sharpening_preview, None);
    assert_eq!(e.overlay(), Overlay::None);
    Ok(())
}
