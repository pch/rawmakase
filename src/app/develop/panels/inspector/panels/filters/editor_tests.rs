//! UI layout bounds assertions (AccessKit) and `shots_` visual inspection tests
//! for Extension Filters (Develop panel, Masking subsection, all 5 filter states,
//! and Export preflight warning modal).
use crate::app::Editor;
use crate::app::extensions::filters::{
    ExportFilterPreflight, FilterDescriptor, FilterExtensionState, add_global_filter,
    add_mask_filter,
};
use crate::app::ui::shots;
use crate::develop::filters::{FilterNotice, FilterNoticeKind};
use crate::model::filters::{FilterInstance, FilterStage};
use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use eframe::egui;
use rawmakase_extensions::protocol::manifest::{
    Filter, FilterParam, FilterParamControl, FilterScope, FilterStage as ManifestStage,
    MaskBlend as ManifestMaskBlend,
};
use std::collections::BTreeMap;

fn sample_film_look_descriptor() -> FilterDescriptor {
    FilterDescriptor {
        extension_id: "dev.jane.optics".into(),
        extension_name: "Portrait & Optics".into(),
        state: FilterExtensionState::Enabled,
        compile_error: None,
        spec: Filter {
            id: "film-look".into(),
            name: "Film Print Look".into(),
            description: Some("Parametric print look".into()),
            stage: ManifestStage::Display,
            scope: FilterScope::Both,
            mask_blend: Some(ManifestMaskBlend::Auto),
            hdr: true,
            params_version: 1,
            kind: Some(rawmakase_extensions::protocol::manifest::FilterPassKind::Point),
            reach: None,
            entry: None,
            gpu: "filters/look.wgsl".into(),
            cpu: "filters/look.wasm".into(),
            buffers: Vec::new(),
            passes: Vec::new(),
            params: vec![
                FilterParam {
                    id: "strength".into(),
                    name: "Strength".into(),
                    control: FilterParamControl::Slider([0.0, 100.0]),
                    default: serde_json::json!(65.0),
                    step: Some(1.0),
                    unit: Some("%".into()),
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "stock".into(),
                    name: "Film Stock".into(),
                    control: FilterParamControl::Choice(vec![
                        "Portra 400".into(),
                        "Tri-X".into(),
                        "Cinestill 800T".into(),
                    ]),
                    default: serde_json::json!("Portra 400"),
                    step: None,
                    unit: None,
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "quality".into(),
                    name: "Mode".into(),
                    control: FilterParamControl::Segmented(vec![
                        "Soft".into(),
                        "Balanced".into(),
                        "Crisp".into(),
                    ]),
                    default: serde_json::json!("Balanced"),
                    step: None,
                    unit: None,
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "preserve-highlights".into(),
                    name: "Preserve Roll-Off".into(),
                    control: FilterParamControl::Toggle,
                    default: serde_json::json!(true),
                    step: None,
                    unit: None,
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "tint".into(),
                    name: "Shadow Tint".into(),
                    control: FilterParamControl::Color,
                    default: serde_json::json!([0.18, 0.34, 0.48]),
                    step: None,
                    unit: None,
                    centred: false,
                    section: Some("Tone Curve".into()),
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "tone".into(),
                    name: "Response Curve".into(),
                    control: FilterParamControl::Curve,
                    default: serde_json::json!([
                        [0.0, 0.0],
                        [0.25, 0.21],
                        [0.75, 0.80],
                        [1.0, 1.0]
                    ]),
                    step: None,
                    unit: None,
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
            ],
        },
    }
}

fn sample_grain_descriptor() -> FilterDescriptor {
    FilterDescriptor {
        extension_id: "dev.jane.optics".into(),
        extension_name: "Portrait & Optics".into(),
        state: FilterExtensionState::Enabled,
        compile_error: None,
        spec: Filter {
            id: "analog-grain".into(),
            name: "Analog Grain".into(),
            description: None,
            stage: ManifestStage::Finish,
            scope: FilterScope::Global,
            mask_blend: None,
            hdr: false,
            params_version: 1,
            kind: Some(rawmakase_extensions::protocol::manifest::FilterPassKind::Point),
            reach: None,
            entry: None,
            gpu: "filters/grain.wgsl".into(),
            cpu: "filters/grain.wasm".into(),
            buffers: Vec::new(),
            passes: Vec::new(),
            params: vec![FilterParam {
                id: "amount".into(),
                name: "Amount".into(),
                control: FilterParamControl::Slider([0.0, 100.0]),
                default: serde_json::json!(30.0),
                step: Some(1.0),
                unit: Some("%".into()),
                centred: false,
                section: None,
                visible_when: None,
                help: None,
            }],
        },
    }
}

fn sample_skin_descriptor() -> FilterDescriptor {
    FilterDescriptor {
        extension_id: "dev.jane.portrait".into(),
        extension_name: "Portrait Studio".into(),
        state: FilterExtensionState::Enabled,
        compile_error: None,
        spec: Filter {
            id: "skin-even-tone".into(),
            name: "Skin Even Tone".into(),
            description: None,
            stage: ManifestStage::Display,
            scope: FilterScope::Mask,
            mask_blend: Some(ManifestMaskBlend::Kernel),
            hdr: true,
            params_version: 1,
            kind: Some(rawmakase_extensions::protocol::manifest::FilterPassKind::Point),
            reach: None,
            entry: None,
            gpu: "filters/skin.wgsl".into(),
            cpu: "filters/skin.wasm".into(),
            buffers: Vec::new(),
            passes: Vec::new(),
            params: vec![
                FilterParam {
                    id: "evenness".into(),
                    name: "Evenness".into(),
                    control: FilterParamControl::Slider([0.0, 100.0]),
                    default: serde_json::json!(45.0),
                    step: Some(1.0),
                    unit: Some("%".into()),
                    centred: false,
                    section: None,
                    visible_when: None,
                    help: None,
                },
                FilterParam {
                    id: "hue".into(),
                    name: "Hue Shift".into(),
                    control: FilterParamControl::Angle,
                    default: serde_json::json!(4.0),
                    step: Some(1.0),
                    unit: Some("°".into()),
                    centred: true,
                    section: None,
                    visible_when: None,
                    help: None,
                },
            ],
        },
    }
}

fn node_bounds(update: &egui::accesskit::TreeUpdate, name: &str) -> egui::accesskit::Rect {
    let (_, node) = update
        .nodes
        .iter()
        .find(|(_, n)| n.bounds().is_some() && n.label().is_some_and(|l| l == name))
        .unwrap_or_else(|| {
            let names: Vec<_> = update
                .nodes
                .iter()
                .filter_map(|(_, n)| n.bounds().and_then(|_| n.label()))
                .collect();
            panic!("AccessKit node '{name}' with bounds not found; available: {names:?}")
        });
    node.bounds().expect("node has bounds")
}

/// Pins key layout invariants of the Extension Filters UI using AccessKit node bounds:
/// - Card header switch and action buttons share the same vertical middle
/// - Action buttons share equal height
/// - Parameter labels sit on their controls' vertical middle
/// - Export preflight modal buttons share the same height and vertical middle
#[test]
fn extension_filters_card_alignment_and_bounds() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);

    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Effects;
    let look = sample_film_look_descriptor();
    let grain = sample_grain_descriptor();
    editor
        .core
        .extensions
        .filters
        .register_for_test(look.clone(), None);
    editor
        .core
        .extensions
        .filters
        .register_for_test(grain.clone(), None);

    let mut recipe = editor.core.document.edit.recipe().clone();
    add_global_filter(&mut recipe, &look).unwrap();
    add_global_filter(&mut recipe, &grain).unwrap();
    editor.core.document.edit.replace(recipe);

    // Open the Filters section explicitly for the frame.
    let run_panel = |editor: &mut Editor| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::app::ui::widgets::set_section_open(ui, "Filters", true);
            egui::Panel::right("filters-test")
                .exact_size(300.)
                .show(ui, |ui| {
                    editor.controls(ui);
                });
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("accesskit")
    };
    let _ = run_panel(&mut editor);
    let update = run_panel(&mut editor);

    let mid = |r: egui::accesskit::Rect| (r.y0 + r.y1) * 0.5;
    let height = |r: egui::accesskit::Rect| r.y1 - r.y0;

    let sw = node_bounds(&update, "Toggle Film Print Look");
    let up = node_bounds(&update, "Move Film Print Look Up");
    let dn = node_bounds(&update, "Move Film Print Look Down");
    let rst = node_bounds(&update, "Reset Film Print Look");
    let rm = node_bounds(&update, "Remove Film Print Look");

    assert!(
        (mid(sw) - mid(rm)).abs() < 1.5,
        "header switch mid {} != remove button mid {}",
        mid(sw),
        mid(rm)
    );
    for (name, b) in [("up", up), ("dn", dn), ("rst", rst), ("rm", rm)] {
        assert!(
            (mid(b) - mid(rm)).abs() < 1.0,
            "{name} button mid {} != rm mid {}",
            mid(b),
            mid(rm)
        );
        assert!(
            (height(b) - height(rm)).abs() < 0.5,
            "{name} button height {} != rm height {}",
            height(b),
            height(rm)
        );
    }

    // Label sits on its toggle switch's vertical middle.
    let toggle_lbl = node_bounds(&update, "Preserve Roll-Off");
    let toggle_sw = update
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == egui::accesskit::Role::CheckBox
                && n.label().is_some_and(|l| l == "Preserve Roll-Off")
        })
        .and_then(|(_, n)| n.bounds())
        .expect("toggle switch bounds");
    assert!(
        (mid(toggle_lbl) - mid(toggle_sw)).abs() < 1.5,
        "toggle label mid {} != switch mid {}",
        mid(toggle_lbl),
        mid(toggle_sw)
    );

    // Choice dropdown, Segmented first button, and Toggle switch share the exact same left edge!
    let stock_combo = update
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == egui::accesskit::Role::ComboBox
                && n.label().is_some_and(|l| l == "Film Stock")
        })
        .and_then(|(_, n)| n.bounds())
        .expect("Film Stock combo box bounds");
    let soft_btn = node_bounds(&update, "Soft");
    assert!(
        (stock_combo.x0 - soft_btn.x0).abs() < 1.5,
        "dropdown left {} != segmented left {}",
        stock_combo.x0,
        soft_btn.x0
    );
    assert!(
        (stock_combo.x0 - toggle_sw.x0).abs() < 2.5,
        "dropdown left {} != toggle switch left {}",
        stock_combo.x0,
        toggle_sw.x0
    );

    // Export preflight modal: Cancel and Export Without Filters share height and middle.
    editor.open_filter_preflight_for_test(ExportFilterPreflight {
        affected_photos: 2,
        issues: vec![
            "Analog Grain doesn't support HDR".into(),
            "Needs Soft Glow from dev.acme.glow, which isn't installed".into(),
        ],
        missing_extensions: vec!["dev.acme.glow".into()],
    });
    let run_modal = |editor: &mut Editor| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            editor.export_windows(ui.ctx());
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("accesskit")
    };
    let _ = run_modal(&mut editor);
    let modal_update = run_modal(&mut editor);
    let cancel = node_bounds(&modal_update, "Cancel");
    let proceed = node_bounds(&modal_update, "Export Without Filters");
    assert!(
        (mid(cancel) - mid(proceed)).abs() < 1.0,
        "modal button middles differ: {} vs {}",
        mid(cancel),
        mid(proceed)
    );
    assert!(
        (height(cancel) - height(proceed)).abs() < 0.5,
        "modal button heights differ: {} vs {}",
        height(cancel),
        height(proceed)
    );
}

#[test]
fn shots_of_extension_filters_panel() {
    // 1. Empty state (filters installed, none added yet).
    shots::shot(
        "extension-filters-empty",
        egui::vec2(320., 110.),
        |editor, _| {
            editor
                .core
                .extensions
                .filters
                .register_for_test(sample_film_look_descriptor(), None);
        },
        |editor, ctx| {
            shots::panel(ctx, 320., |ui| {
                crate::app::ui::widgets::set_section_open(ui, "Filters", true);
                let palette = crate::app::ui::theme::palette(ctx);
                let mut r = editor.core.document.edit.recipe().clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                super::show(
                    ui,
                    &mut step,
                    &mut r,
                    &editor.core.extensions.filters,
                    &editor.core.filter_notices,
                    &palette,
                );
            });
        },
    );

    // 2. Typical state (Display look with full controls + Finish grain).
    shots::shot(
        "extension-filters-typical",
        egui::vec2(320., 660.),
        |editor, _| {
            let look = sample_film_look_descriptor();
            let grain = sample_grain_descriptor();
            editor
                .core
                .extensions
                .filters
                .register_for_test(look.clone(), None);
            editor
                .core
                .extensions
                .filters
                .register_for_test(grain.clone(), None);
            let mut r = editor.core.document.edit.recipe().clone();
            add_global_filter(&mut r, &look).unwrap();
            add_global_filter(&mut r, &grain).unwrap();
            editor.core.document.edit.replace(r);
        },
        |editor, ctx| {
            shots::panel(ctx, 320., |ui| {
                crate::app::ui::widgets::set_section_open(ui, "Filters", true);
                let palette = crate::app::ui::theme::palette(ctx);
                let mut r = editor.core.document.edit.recipe().clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                super::show(
                    ui,
                    &mut step,
                    &mut r,
                    &editor.core.extensions.filters,
                    &editor.core.filter_notices,
                    &palette,
                );
            });
        },
    );

    // 3. All non-healthy states + long name truncation.
    shots::shot(
        "extension-filters-states",
        egui::vec2(320., 740.),
        |editor, _| {
            let mut long_disabled = sample_film_look_descriptor();
            long_disabled.extension_id = "dev.studio.cinema".into();
            long_disabled.extension_name = "Cinema Emulation Suite".into();
            long_disabled.spec.id = "long-name".into();
            long_disabled.spec.name = "Kodak Vision3 500T Anamorphic Halation Deluxe".into();
            long_disabled.spec.params.clear();
            long_disabled.state = FilterExtensionState::Disabled;

            let hdr_unsupported = sample_grain_descriptor();
            let mut failing = sample_grain_descriptor();
            failing.extension_id = "dev.acme.broken".into();
            failing.extension_name = "Acme Broken".into();
            failing.spec.id = "bad-kernel".into();
            failing.spec.name = "Experimental Glow".into();
            failing.spec.hdr = true;
            failing.spec.params.clear();

            editor
                .core
                .extensions
                .filters
                .register_for_test(long_disabled.clone(), None);
            editor
                .core
                .extensions
                .filters
                .register_for_test(hdr_unsupported.clone(), None);
            editor
                .core
                .extensions
                .filters
                .register_for_test(failing.clone(), None);

            let mut r = editor.core.document.edit.recipe().clone();
            r.hdr.enabled = true;
            add_global_filter(&mut r, &long_disabled).unwrap();
            r.filters.push(FilterInstance {
                instance_id: "missing-1".into(),
                extension_id: "dev.unknown.pack".into(),
                filter_id: "pro-mist".into(),
                enabled: true,
                stage: FilterStage::Display,
                params_version: 1,
                seed: 7,
                params: BTreeMap::new(),
            });
            add_global_filter(&mut r, &hdr_unsupported).unwrap();
            let fail_id = add_global_filter(&mut r, &failing).unwrap();
            editor.core.filter_notices.push(FilterNotice {
                instance_id: fail_id,
                extension_id: failing.extension_id,
                filter_id: failing.spec.id,
                filter_name: failing.spec.name,
                mask_group: None,
                kind: FilterNoticeKind::RuntimeFault,
                message: "Experimental Glow failed: non-finite output".into(),
            });
            editor.core.document.edit.replace(r);
        },
        |editor, ctx| {
            shots::panel(ctx, 320., |ui| {
                crate::app::ui::widgets::set_section_open(ui, "Filters", true);
                let palette = crate::app::ui::theme::palette(ctx);
                let mut r = editor.core.document.edit.recipe().clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                super::show(
                    ui,
                    &mut step,
                    &mut r,
                    &editor.core.extensions.filters,
                    &editor.core.filter_notices,
                    &palette,
                );
            });
        },
    );

    // 4. Masked Filters subsection.
    shots::shot(
        "extension-filters-mask",
        egui::vec2(320., 265.),
        |editor, _| {
            let skin = sample_skin_descriptor();
            editor
                .core
                .extensions
                .filters
                .register_for_test(skin.clone(), None);
            let mut r = editor.core.document.edit.recipe().clone();
            let mut mask = MaskGroup {
                name: "Portrait Skin".into(),
                components: vec![MaskComponent {
                    shape: MaskShape::Radial {
                        center: [0.5, 0.5],
                        radii: [0.3, 0.3],
                        angle: 0.0,
                        feather: 0.4,
                    },
                    op: MaskOp::Add,
                    invert: false,
                    opacity: 1.0,
                    invert_after: false,
                }],
                amount: 1.0,
                ..Default::default()
            };
            add_mask_filter(&mut mask, &skin).unwrap();
            r.masks.push(mask);
            editor.core.document.edit.replace(r);
        },
        |editor, ctx| {
            shots::panel(ctx, 320., |ui| {
                crate::app::ui::widgets::set_section_open(ui, "Mask: Filters", true);
                let palette = crate::app::ui::theme::palette(ctx);
                let mut r = editor.core.document.edit.recipe().clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                super::show_mask_filters(
                    ui,
                    &mut step,
                    0,
                    &mut r,
                    &editor.core.extensions.filters,
                    &editor.core.filter_notices,
                    &palette,
                );
            });
        },
    );

    // 5. Export preflight warning modal.
    shots::shot(
        "extension-filters-export-preflight",
        egui::vec2(640., 400.),
        |editor, _| {
            editor.open_filter_preflight_for_test(ExportFilterPreflight {
                affected_photos: 3,
                issues: vec![
                    "Analog Grain doesn't support HDR".into(),
                    "Needs Pro-Mist from dev.acme.optics, which isn't installed".into(),
                ],
                missing_extensions: vec!["dev.acme.optics".into()],
            });
        },
        |editor, ctx| {
            editor.export_windows(ctx);
        },
    );

    // 6. Filter-only extension install confirmation dialog.
    shots::shot(
        "extension-filters-install-offer",
        egui::vec2(520., 400.),
        |editor, _| {
            let manifest = rawmakase_extensions::protocol::manifest::Manifest::parse(
                r#"[extension]
id = "dev.jane.skin-retouch"
name = "Skin Retouch"
version = "0.2.0"
rawmakase = ">=0.13"
api = 5
authors = ["Jane Doe"]
description = "Frequency-separation skin smoothing filter for Develop masks."

[[filter]]
id = "skin-smooth"
name = "Skin Smooth"
stage = "finish"
scope = "mask"
kind = "point"
mask-blend = "auto"
gpu = "filters/skin.wgsl"
cpu = "filters/skin.wasm"
"#,
            )
            .unwrap();
            editor.extension_page.offer = Some(crate::app::extensions::Offered::File {
                path: std::path::PathBuf::from("/tmp/dev.jane.skin-retouch-0.2.0.rmext"),
                manifest: Box::new(manifest),
            });
        },
        |editor, ctx| {
            editor.draw_extension_offer_for_test(ctx);
        },
    );
}

#[test]
fn curve_evaluation_matches_fritsch_carlson_and_tight_points_never_panic() {
    let pts = vec![[0.0, 0.0], [0.5, 0.7], [1.0, 1.0]];
    let y_mid = super::eval_monotone_curve(&pts, 0.5);
    assert!((y_mid - 0.7).abs() < 1e-5);
    // Monotone cubic Hermite curves bend smoothly above the linear chord between (0,0) and (0.5,0.7)
    let y_q = super::eval_monotone_curve(&pts, 0.25);
    assert!(
        y_q > 0.35 && y_q < 0.7,
        "unexpected cubic value y(0.25)={y_q}"
    );

    // Closely-spaced saved points (< 0.01 apart) must render & clamp safely without panicking.
    let mut tight = vec![[0.0, 0.0], [0.5, 0.4], [0.502, 0.6], [1.0, 1.0]];
    let ctx = egui::Context::default();
    let palette = crate::app::ui::theme::palette(&ctx);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            super::draw_curve_control(ui, "Tight", &mut tight, &[[0.0, 0.0], [1.0, 1.0]], &palette);
        });
    });
    out.textures_delta.clear();
}
