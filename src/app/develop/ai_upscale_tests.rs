use crate::ai_upscale::{State, Update};
use crate::app::worker::{EditablePreviewSource, OpenedFrom};
use crate::camera_data::{CameraImage, Metadata};
use crate::develop::AiSource;
use eframe::egui;
use std::sync::Arc;

fn make_image(w: u32, h: u32) -> Arc<CameraImage> {
    Arc::new(CameraImage {
        width: w,
        height: h,
        recovered: std::sync::OnceLock::new(),
        pixels: vec![[0.25, 0.25, 0.25]; (w * h) as usize].into(),
        metadata: Metadata {
            width: w,
            height: h,
            raw_width: w,
            raw_height: h,
            crop_width: w,
            crop_height: h,
            wb: [1.0, 1.0, 1.0],
            daylight_wb: [1.0, 1.0, 1.0],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}

#[test]
fn offline_editable_preview_refuses_ai_upscale_without_poisoning_cache() {
    let ctx = egui::Context::default();
    let (mut e, plain) =
        crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let temp = tempfile::NamedTempFile::new().unwrap();
    let original = crate::storage::Identity::read(temp.path()).unwrap();
    e.core.document.from = OpenedFrom::EditablePreview(EditablePreviewSource {
        file: temp.path().to_path_buf(),
        original,
    });
    e.change_edit(None, |r| r.switch_ai_upscale(true));
    e.request_ai_upscale(&plain);
    assert!(!e.core.document.ai_upscale.asked_for(&plain));
    assert!(e.core.document.ai_upscale.status().is_none());
    assert!(e.core.document.ai_upscale.source().is_none());
}

#[test]
fn oversized_photo_refuses_ai_upscale_cleanly() {
    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let oversized = Arc::new(CameraImage {
        width: 10_000,
        height: 7_000,
        recovered: std::sync::OnceLock::new(),
        pixels: Vec::new().into(),
        metadata: Metadata {
            width: 10_000,
            height: 7_000,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.change_edit(None, |r| r.switch_ai_upscale(true));
    e.request_ai_upscale(&oversized);
    assert!(e.core.document.ai_upscale.failed);
    assert!(matches!(
        e.core.document.ai_upscale.status(),
        Some(State::Failed(msg)) if msg.contains("65")
    ));
}

#[test]
fn effective_image_for_swaps_to_2x_only_when_ready_and_enabled() {
    let ctx = egui::Context::default();
    let (mut e, plain) =
        crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let upscaled = make_image(plain.width * 2, plain.height * 2);

    // Off -> 1x
    let eff = e
        .effective_image_for(e.core.document.edit.recipe())
        .unwrap();
    assert!(Arc::ptr_eq(&eff, &plain));

    // Enabled, not yet ready -> 1x
    e.change_edit(None, |r| r.switch_ai_upscale(true));
    let eff = e
        .effective_image_for(e.core.document.edit.recipe())
        .unwrap();
    assert!(Arc::ptr_eq(&eff, &plain));

    // Deliver Ready 2x -> 2x
    e.core.document.ai_upscale.begin_test_request(&plain);
    e.ai_upscale_update(
        1,
        Update {
            plain: Arc::downgrade(&plain),
            state: State::Ready(AiSource::upscale(upscaled.clone())),
        },
    );
    assert!(e.core.document.ai_upscale.is_complete());
    let eff = e
        .effective_image_for(e.core.document.edit.recipe())
        .unwrap();
    assert!(Arc::ptr_eq(&eff, &upscaled));

    // Stale update for another image is ignored
    let other = make_image(plain.width, plain.height);
    e.ai_upscale_update(
        1,
        Update {
            plain: Arc::downgrade(&other),
            state: State::Failed("stale".into()),
        },
    );
    assert!(e.core.document.ai_upscale.is_complete());
    assert!(!e.core.document.ai_upscale.failed);
}

#[test]
fn stale_failed_update_from_released_request_does_not_clear_replacement() {
    let ctx = egui::Context::default();
    let (mut e, plain) =
        crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
    let upscaled = make_image(plain.width * 2, plain.height * 2);
    e.change_edit(None, |r| r.switch_ai_upscale(true));

    // Simulate a replacement request (id = 2) after an earlier request (id = 1)
    // was released. A late Failed update from request 1 must be ignored.
    e.core.document.ai_upscale.requested = Some((
        Arc::downgrade(&plain),
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        2,
    ));
    e.ai_upscale_update(
        1,
        Update {
            plain: Arc::downgrade(&plain),
            state: State::Failed("old failure".into()),
        },
    );
    assert!(!e.core.document.ai_upscale.failed);
    assert!(e.core.document.ai_upscale.requested.is_some());

    // The replacement request's Ready update is still accepted.
    e.ai_upscale_update(
        2,
        Update {
            plain: Arc::downgrade(&plain),
            state: State::Ready(AiSource::upscale(upscaled)),
        },
    );
    assert!(e.core.document.ai_upscale.is_complete());
    assert!(!e.core.document.ai_upscale.failed);
}

#[test]
fn visible_before_recipe_with_ai_upscale_keeps_request_active() {
    let ctx = egui::Context::default();
    let (mut e, plain) =
        crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);

    // After has AI Upscale off, Before has AI Upscale on, and Before is visible.
    let mut before = crate::model::recipe::Recipe::default();
    before.switch_ai_upscale(true);
    e.core.document.before = Some(before);
    e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
    assert!(
        e.photo_needs_ai_upscale(&plain),
        "visible Before pane with AI Upscale on must need AI Upscale"
    );

    // Turning Compare off releases the requirement.
    e.view.compare = crate::app::develop::before_after::Compare::Off;
    assert!(!e.photo_needs_ai_upscale(&plain));
}
