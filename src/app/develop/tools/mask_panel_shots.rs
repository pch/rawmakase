//! Shots of the Masking drawer in the states people meet ([`crate::app::ui::shots`]).
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::ui::shots;
use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use eframe::egui;

/// The adjustments panel's usual width, less its frame.
pub(in crate::app) const WIDTH: f32 = 320.;

fn brush() -> MaskComponent {
    MaskComponent::new(MaskShape::Brush { strokes: vec![] })
}
fn linear() -> MaskComponent {
    MaskComponent::new(MaskShape::Linear {
        from: [0.5, 0.2],
        to: [0.5, 0.6],
    })
}
fn radial() -> MaskComponent {
    MaskComponent::new(MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.2, 0.3],
        angle: 0.,
        feather: 0.5,
    })
}
fn luminance() -> MaskComponent {
    MaskComponent::new(MaskShape::LuminanceRange {
        low: 0.5,
        high: 1.,
        falloff: [0.15, 0.],
    })
}
fn color_range() -> MaskComponent {
    MaskComponent::new(MaskShape::ColorRange {
        samples: vec![crate::model::masks::ColorSample::Point([0.7, 0.05, 0.08])],
        amount: 0.5,
    })
}
fn group(name: &str, components: Vec<MaskComponent>) -> MaskGroup {
    MaskGroup {
        name: name.into(),
        components,
        ..Default::default()
    }
}
/// The usual photo's masks: a brushed face with a gradient taken out, a sky
/// and a vignette, the last hidden.
fn masks() -> Vec<MaskGroup> {
    let mut minus = linear();
    minus.op = MaskOp::Subtract;
    let mut vignette = group("Vignette", vec![radial()]);
    vignette.hidden = true;
    vec![
        group("Face", vec![brush(), minus]),
        group(
            "Bright sky",
            vec![linear(), {
                let mut l = luminance();
                l.op = MaskOp::Intersect;
                l
            }],
        ),
        vignette,
    ]
}
fn drawer(name: &str, height: f32, setup: impl FnOnce(&mut Editor)) {
    drawer_after(name, height, setup, |_| {});
}
/// Draws the Masking drawer inside a fixed-height panel matching Develop's
/// right-hand adjustments panel.
pub(in crate::app) fn draw_drawer(e: &mut Editor, ctx: &egui::Context, height: f32) {
    draw_drawer_at(e, ctx, egui::Pos2::ZERO, height);
}

fn draw_drawer_at(e: &mut Editor, ctx: &egui::Context, position: egui::Pos2, height: f32) {
    let fill = crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
    egui::Area::new(egui::Id::new("shot-panel"))
        .fixed_pos(position)
        .show(ctx, |ui| {
            egui::Frame::side_top_panel(&ctx.global_style())
                .fill(fill)
                .show(ui, |ui| {
                    let size = egui::Vec2::new(WIDTH, height);
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    // As the adjustments panel holds a drawer.
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    let _labels = crate::app::ui::widgets::LabelColumn::enter(
                        ui,
                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                    );
                    e.tool_drawer(ui);
                    e.reconcile_view();
                });
        });
}
/// As [`drawer`], once `act` has driven it, as by clicking a menu open.
fn drawer_after(
    name: &str,
    height: f32,
    setup: impl FnOnce(&mut Editor),
    act: impl FnOnce(&mut egui_kittest::Harness<'_, Option<Editor>>),
) {
    shots::shot_after(
        name,
        egui::Vec2::new(WIDTH + 20., height),
        |e, _| {
            e.core.module = crate::app::Module::Develop;
            e.view.set_tool(Tool::Mask);
            setup(e);
        },
        move |e, ctx| draw_drawer(e, ctx, height),
        act,
    );
}

#[test]
fn shots_mask_panel() {
    drawer("mask-panel-empty", 360., |_| {});
    drawer("mask-panel-brush", 1250., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-brush-erase", 1250., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(0), Some(0));
        e.view.masking.set_brush(2);
    });
    drawer("mask-panel-subtracted-gradient", 1150., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(0), Some(1));
    });
    drawer("mask-panel-luminance", 1250., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(1), Some(1));
    });
    // Luminance range with a midtone band and independent falloff on both sides.
    drawer("mask-panel-luminance-midtones", 640., |e| {
        let mid = MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.35,
            high: 0.72,
            falloff: [0.15, 0.12],
        });
        e.core.document.edit.setup_mut().masks = vec![group("Midtones", vec![mid])];
        e.select_mask(Some(0), Some(0));
    });
    // Zero falloff and narrow range: range grips and falloff pins stay distinct.
    drawer("mask-panel-luminance-hard-edge", 640., |e| {
        let hard = MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.42,
            high: 0.58,
            falloff: [0., 0.],
        });
        e.core.document.edit.setup_mut().masks = vec![group("Hard band", vec![hard])];
        e.select_mask(Some(0), Some(0));
    });
    // A mask of one part, as most are.
    drawer("mask-panel-single-gradient", 900., |e| {
        e.core.document.edit.setup_mut().masks = vec![group("", vec![linear()])];
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-entire-image", 900., |e| {
        let mut minus = radial();
        minus.op = MaskOp::Subtract;
        e.core.document.edit.setup_mut().masks = vec![
            group(
                "Base grade",
                vec![MaskComponent::new(MaskShape::EntireImage), minus],
            ),
            group(
                "Entire Image",
                vec![MaskComponent::new(MaskShape::EntireImage)],
            ),
        ];
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-single-brush", 1150., |e| {
        e.core.document.edit.setup_mut().masks = vec![group("", vec![brush()])];
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-none-selected", 500., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(None, None);
    });
    let sky_without_red = |e: &mut Editor| {
        let mut minus = color_range();
        minus.op = MaskOp::Subtract;
        e.core.document.edit.setup_mut().masks = vec![group("Sky", vec![linear(), minus])];
    };
    drawer("mask-panel-subtracted-color-range", 1300., |e| {
        sky_without_red(e);
        e.select_mask(Some(0), Some(1));
    });
    drawer("mask-panel-gradient-part", 1300., |e| {
        sky_without_red(e);
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-long-names", 520., |e| {
        let mut masks = masks();
        masks[0].name = "Face and hands of the woman on the left, warmer".into();
        masks[2].name = "A vignette with a very long name that goes on".into();
        e.core.document.edit.setup_mut().masks = masks;
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-renaming", 520., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(1), Some(0));
        let id = e.core.document.edit.mask_id(1).expect("a mask");
        e.view.masking.renaming = Some(super::Renaming {
            mask: id,
            name: "Bright sky".into(),
            focused: false,
            shown: 0,
        });
    });
    drawer("mask-panel-waiting-gradient", 520., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.create_mask(super::Kind::Linear, None);
    });
    drawer("mask-panel-waiting-radial", 520., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.create_mask(super::Kind::Radial, None);
    });
    drawer("mask-panel-waiting-color-range", 520., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.create_mask(super::Kind::Color, None);
    });
    drawer("mask-panel-waiting-no-masks", 360., |e| {
        e.create_mask(super::Kind::Linear, None);
    });
    // A fuller list showing every kind's icon on closed rows, including
    // single-part and multi-part masks.
    drawer("mask-panel-all-kinds", 640., |e| {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SKY, FEATURE_SUBJECT,
        };
        let bitmap = |feature: &str, invert: bool| {
            let mut c = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                id: "shot".into(),
                width: 8,
                height: 6,
                source: Some(BitmapSource {
                    feature: feature.into(),
                    model: "shot".into(),
                    input: "auto".into(),
                }),
                sampling: BITMAP_SAMPLING,
            }));
            c.invert = invert;
            c
        };
        let mut minus = linear();
        minus.op = MaskOp::Subtract;
        let mut vignette = group("Vignette", vec![radial()]);
        vignette.hidden = true;
        e.core.document.edit.setup_mut().masks = vec![
            group("Subject", vec![bitmap(FEATURE_SUBJECT, false)]),
            group("Sky", vec![bitmap(FEATURE_SKY, false)]),
            group("Background", vec![bitmap(FEATURE_SUBJECT, true)]),
            group("Face", vec![brush(), minus]),
            group("Grass", vec![color_range()]),
            group("Shadows", vec![luminance()]),
            group("Horizon burn", vec![linear()]),
            vignette,
        ];
        e.select_mask(Some(3), Some(0));
    });
    drawer_after(
        "mask-panel-create-menu",
        700.,
        |e| {
            e.core.document.edit.setup_mut().masks = masks();
            e.select_mask(Some(0), Some(0));
        },
        |h| {
            use egui_kittest::kittest::Queryable;
            h.get_by_label("Create New Mask").click();
            h.run_steps(4);
        },
    );
    drawer_after(
        "mask-panel-add-menu",
        900.,
        |e| {
            e.core.document.edit.setup_mut().masks = masks();
            e.select_mask(Some(0), Some(0));
        },
        |h| {
            use egui_kittest::kittest::Queryable;
            h.get_by_label_contains("Subtract").click();
            h.run_steps(4);
        },
    );
    shots::shot_clicking(
        "mask-panel-mask-menu",
        egui::Vec2::new(WIDTH + 20., 700.),
        &["Face mask options"],
        None,
        |e, _| {
            e.core.module = crate::app::Module::Develop;
            e.view.set_tool(Tool::Mask);
            let mut m = masks();
            m[0].adjust.exposure = 0.5;
            e.core.document.edit.setup_mut().masks = m;
            e.select_mask(Some(0), Some(0));
        },
        |e, ctx| draw_drawer(e, ctx, 700.),
    );
    drawer_after(
        "mask-panel-part-menu",
        700.,
        |e| {
            e.core.document.edit.setup_mut().masks = masks();
            e.select_mask(Some(0), Some(1));
        },
        |h| {
            use egui_kittest::kittest::Queryable;
            h.get_by_label("− Linear Gradient options").click();
            h.run_steps(4);
        },
    );
    drawer("mask-panel-stacked-gradients", 900., |e| {
        let mut second = linear();
        second.invert = true;
        let mut m = group("", vec![linear(), second]);
        m.invert = true;
        e.core.document.edit.setup_mut().masks = vec![m];
        e.select_mask(Some(0), Some(1));
    });
    drawer("mask-panel-long-inverted", 520., |e| {
        let mut masks = masks();
        masks[0].name = "Face and hands of the woman on the left, warmer".into();
        masks[0].invert = true;
        e.core.document.edit.setup_mut().masks = masks;
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-inverted-boundary", 720., |e| {
        let mut sub = linear();
        sub.op = MaskOp::Subtract;
        let mut m = group("Subject", vec![brush(), sub]);
        m.invert = true;
        m.add_component(radial()).unwrap();
        e.core.document.edit.setup_mut().masks = vec![m];
        e.select_mask(Some(0), Some(2));
    });
    // Realistic right-panel height with adjustments scrolled underneath the
    // pinned mask list and Luminance Range card.
    drawer_after(
        "mask-panel-pinned-scrolled",
        680.,
        |e| {
            e.core.document.edit.setup_mut().masks = masks();
            e.select_mask(Some(1), Some(1));
        },
        |h| {
            h.hover_at(egui::Pos2::new(WIDTH / 2., 560.));
            h.run_steps(2);
            h.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::Vec2::new(0., -360.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(4);
        },
    );
    // Pinned part settings card collapsed to its header row.
    drawer("mask-panel-part-collapsed", 680., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(0), Some(0));
        e.view.masking.part_collapsed = true;
    });
    // Short drawer: unpins so mask list, part settings and sliders scroll together.
    drawer("mask-panel-short-unpinned", 380., |e| {
        e.core.document.edit.setup_mut().masks = masks();
        e.select_mask(Some(1), Some(1));
    });
    // Realistic height with a Linear Gradient (no part settings card) scrolled
    // under the pinned mask list.
    drawer_after(
        "mask-panel-gradient-scrolled",
        600.,
        |e| {
            e.core.document.edit.setup_mut().masks = masks();
            e.select_mask(Some(0), Some(1));
        },
        |h| {
            h.hover_at(egui::Pos2::new(WIDTH / 2., 420.));
            h.run_steps(2);
            h.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::Vec2::new(0., -240.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(4);
        },
    );
    // Realistic height with many masks: the pinned list caps its height and
    // scrolls internally so the inspector stays reachable below.
    drawer("mask-panel-many-masks-pinned", 680., |e| {
        e.core.document.edit.setup_mut().masks = (1..=10)
            .map(|i| group(&format!("Mask {i}"), vec![linear()]))
            .collect();
        e.select_mask(Some(0), Some(0));
    });
    // Color subsection expanded with active edits so chromatic rails (Temp,
    // Tint, Hue, Color Hue, Color Sat) and Tone's collapsed edited indicator
    // are all visible together.
    drawer_after(
        "mask-panel-color-section",
        740.,
        |e| {
            let mut mask = group("Sky", vec![linear()]);
            mask.adjust.exposure = -0.5;
            mask.adjust.highlights = -0.35;
            mask.adjust.temperature = 0.25;
            mask.adjust.tint = -0.15;
            mask.adjust.hue = 30.;
            mask.adjust.color = [0.62, 0.45];
            e.core.document.edit.setup_mut().masks = vec![mask];
            e.select_mask(Some(0), Some(0));
        },
        |h| {
            super::MaskTool::set_group_collapsed(&h.ctx, 0, true);
            h.run_steps(4);
        },
    );
    // A mask's White Balance row on a RAW photo: relative, in kelvin, its menu open, its
    // selector out, and on a JPEG the mask was pasted to.
    let lit = |kelvin: bool, raw: bool| {
        move |e: &mut Editor| {
            let metadata = crate::camera_data::Metadata {
                wb: if raw { [2., 1., 1.5] } else { [1.; 3] },
                source: if raw {
                    crate::camera_data::Source::Raw
                } else {
                    crate::camera_data::Source::Rendered
                },
                ..Default::default()
            };
            e.core.document.metadata = Some(metadata);
            let mut mask = group("Window light", vec![linear()]);
            mask.adjust.temperature = -0.45;
            mask.adjust.tint = 0.12;
            let recipe = e.core.document.edit.setup_mut();
            recipe.temperature = 5200.;
            recipe.tint = 6.;
            if kelvin {
                mask.use_kelvin(5200., 6.);
            }
            recipe.masks = vec![mask];
            e.select_mask(Some(0), Some(0));
        }
    };
    let tone_closed = |h: &mut egui_kittest::Harness<'_, Option<Editor>>| {
        super::MaskTool::set_group_collapsed(&h.ctx, 0, true);
        h.run_steps(4);
    };
    drawer_after(
        "mask-panel-wb-relative",
        620.,
        lit(false, true),
        tone_closed,
    );
    drawer_after("mask-panel-wb-kelvin", 620., lit(true, true), tone_closed);
    drawer_after(
        "mask-panel-wb-kelvin-jpeg",
        620.,
        lit(true, false),
        tone_closed,
    );
    drawer_after("mask-panel-wb-menu", 620., lit(true, true), |h| {
        use egui_kittest::kittest::Queryable;
        tone_closed(h);
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Mask white balance")
            .click();
        h.run_steps(4);
    });
    drawer_after("mask-panel-wb-picking", 620., lit(false, true), |h| {
        use egui_kittest::kittest::Queryable;
        tone_closed(h);
        h.get_by_label("Mask white balance selector").click();
        h.run_steps(4);
    });
    // All four adjustment subsections collapsed, showing edited indicators and
    // per-group reset buttons only on the modified groups (Tone and Presence).
    drawer_after(
        "mask-panel-groups-collapsed",
        460.,
        |e| {
            let mut mask = group("Portrait", vec![linear()]);
            mask.adjust.exposure = 0.4;
            mask.adjust.clarity = 0.25;
            e.core.document.edit.setup_mut().masks = vec![mask];
            e.select_mask(Some(0), Some(0));
        },
        |h| {
            for g in 0..4 {
                super::MaskTool::set_group_collapsed(&h.ctx, g, true);
            }
            h.run_steps(4);
        },
    );

    // Mask drawer with a mask-scoped filter extension enabled: Filters sits
    // directly above Tone, collapsed by default with a `+` button when empty,
    // and open automatically when the mask has filters.
    let skin_descriptor = || {
        use crate::app::extensions::filters::{FilterDescriptor, FilterExtensionState};
        use rawmakase_extensions::protocol::manifest::{
            Filter, FilterParam, FilterParamControl, FilterPassKind, FilterScope,
            FilterStage as ManifestStage, MaskBlend as ManifestMaskBlend,
        };
        FilterDescriptor {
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
                params: vec![
                    FilterParam {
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
                    },
                    FilterParam {
                        id: "preserve".into(),
                        name: "Preserve Texture".into(),
                        control: FilterParamControl::Toggle,
                        default: serde_json::json!(true),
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
    };
    drawer("mask-panel-filters-empty", 760., move |e| {
        e.core
            .extensions
            .filters
            .register_for_test(skin_descriptor(), None);
        e.core.document.edit.setup_mut().masks = vec![group("Face", vec![radial()])];
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-filters-active", 900., move |e| {
        let skin = skin_descriptor();
        e.core
            .extensions
            .filters
            .register_for_test(skin.clone(), None);
        let mut face = group("Face", vec![radial()]);
        crate::app::extensions::filters::add_mask_filter(&mut face, &skin).unwrap();
        e.core.document.edit.setup_mut().masks = vec![face];
        e.select_mask(Some(0), Some(0));
    });
}

#[test]
fn shots_dockable_mask_palette() {
    let stage = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(740., 790.));
    for (name, floating, waiting, part) in [
        ("mask-palette-docked", false, false, 0),
        ("mask-palette-floating", true, false, 0),
        ("mask-palette-waiting", true, true, 0),
        ("mask-palette-linear", true, false, 1),
    ] {
        shots::shot(
            name,
            egui::vec2(stage.width() + WIDTH + 20., stage.height()),
            |e, _| {
                e.core.module = crate::app::Module::Develop;
                e.view.set_tool(Tool::Mask);
                e.core.document.set_image(crate::app::testing::blue_image());
                let mut groups = masks();
                groups[1].name = "Bright sky above the snow-covered mountain".into();
                e.core.document.edit.setup_mut().masks = groups;
                e.select_mask(Some(0), Some(part));
                e.view.masking.palette_fits = true;
                e.egui_views.floating_masks = floating;
                if waiting {
                    e.create_mask(crate::app::develop::tools::mask_tool::Kind::Linear, None);
                }
            },
            |e, ctx| {
                ctx.layer_painter(egui::LayerId::background()).rect_filled(
                    stage,
                    0.,
                    egui::Color32::from_rgb(71, 94, 105),
                );
                draw_drawer_at(e, ctx, stage.right_top(), stage.height());
                if floating {
                    egui::Area::new(egui::Id::new("shot-photo"))
                        .order(egui::Order::Background)
                        .interactable(false)
                        .fixed_pos(stage.min)
                        .show(ctx, |ui| e.mask_palette(ui, stage.shrink(16.)));
                }
            },
        );
    }
}

#[test]
fn shots_mask_color_grading() {
    use crate::app::develop::panels::color_grading::GradingView;
    use crate::model::color_grading::{ColorGrading, Region};

    let edited_grading = ColorGrading {
        shadows: [210. / 360., 0.55, -0.2],
        midtones: [35. / 360., 0.3, 0.1],
        highlights: [50. / 360., 0.45, 0.15],
        global: [300. / 360., 0.2, -0.05],
        blending: 0.7,
        balance: -0.25,
    };

    let collapse_others = |ctx: &egui::Context| {
        for i in 0..4 {
            super::MaskTool::set_group_collapsed(ctx, i, true);
        }
    };

    // 1. 3-Way default (explicitly expanded on a fresh mask).
    drawer_after(
        "mask-panel-grading-3way-default",
        1060.,
        |e| {
            e.core.document.edit.setup_mut().masks = vec![group("Sky", vec![linear()])];
            e.select_mask(Some(0), Some(0));
            e.view.masking.grading_view = GradingView::ThreeWay;
        },
        |h| {
            collapse_others(&h.ctx);
            h.ctx.data_mut(|d| {
                d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                    crate::app::ui::widgets::expanded_sections_id(),
                )
                .insert(super::MASK_COLOR_GRADING_SECTION_KEY.to_string());
            });
            h.run_steps(2);
        },
    );

    // 2. 3-Way edited (opens automatically, shows active dot + Reset button).
    drawer_after(
        "mask-panel-grading-3way-edited",
        1060.,
        move |e| {
            let mut sky = group("Sky", vec![linear()]);
            sky.adjust.grading = edited_grading;
            e.core.document.edit.setup_mut().masks = vec![sky];
            e.select_mask(Some(0), Some(0));
            e.view.masking.grading_view = GradingView::ThreeWay;
        },
        |h| {
            collapse_others(&h.ctx);
            h.run_steps(2);
        },
    );

    // 3. Single-wheel view (Shadows).
    drawer_after(
        "mask-panel-grading-single-shadows",
        980.,
        move |e| {
            let mut sky = group("Sky", vec![linear()]);
            sky.adjust.grading = edited_grading;
            e.core.document.edit.setup_mut().masks = vec![sky];
            e.select_mask(Some(0), Some(0));
            e.view.masking.grading_view = GradingView::Single(Region::Shadows);
        },
        |h| {
            collapse_others(&h.ctx);
            h.run_steps(2);
        },
    );

    // 4. Global wheel view.
    drawer_after(
        "mask-panel-grading-global",
        980.,
        move |e| {
            let mut sky = group("Sky", vec![linear()]);
            sky.adjust.grading = edited_grading;
            e.core.document.edit.setup_mut().masks = vec![sky];
            e.select_mask(Some(0), Some(0));
            e.view.masking.grading_view = GradingView::Single(Region::Global);
        },
        |h| {
            collapse_others(&h.ctx);
            h.run_steps(2);
        },
    );
}

#[test]
fn shots_mask_point_color() {
    use crate::app::develop::tools::mask_tool::MaskEyedropper;
    use crate::model::point_color::PointColor;

    let swatches = || {
        vec![
            PointColor {
                shift: [0.35, -0.2, 0.15],
                variance: -0.3,
                ..PointColor::sampled([3.6, 0.55, 0.35])
            },
            PointColor::sampled([0.4, 0.6, 0.4]),
            PointColor::sampled([2., 0.5, 0.2]),
        ]
    };
    let open = |h: &mut egui_kittest::Harness<'_, Option<Editor>>| {
        for i in 0..4 {
            super::MaskTool::set_group_collapsed(&h.ctx, i, true);
        }
        h.ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                crate::app::ui::widgets::expanded_sections_id(),
            )
            .insert(super::MASK_POINT_COLOR_SECTION_KEY.to_string());
        });
        h.run_steps(2);
    };
    let mask = move |e: &mut Editor, name: &str, points: Vec<PointColor>| {
        let mut sky = group(name, vec![linear()]);
        sky.point_colors = points;
        e.core.document.edit.setup_mut().masks = vec![sky];
        e.select_mask(Some(0), Some(0));
    };
    drawer_after(
        "mask-panel-points-empty",
        560.,
        |e| mask(e, "Sky", vec![]),
        open,
    );
    drawer_after(
        "mask-panel-points-picking",
        560.,
        |e| mask(e, "Sky", vec![]),
        |h| {
            open(h);
            // Once its section is open: the dropper is put away with a folded one.
            let e = h.state_mut().as_mut().expect("the editor");
            let id = e.core.document.edit.mask_id(0).expect("a mask");
            e.take_mask_eyedropper(Some(MaskEyedropper::PointColor(id)));
            h.run_steps(2);
        },
    );
    drawer_after(
        "mask-panel-points-selected",
        1000.,
        |e| {
            mask(e, "The sky behind the lighthouse, colder", swatches());
            e.view.masking.point_color_view.selected = Some(0);
            e.view.masking.point_color_view.visualize = true;
            e.view.masking.point_color_view.ranges = true;
        },
        open,
    );
    drawer_after(
        "mask-panel-points-black-and-white",
        860.,
        |e| {
            mask(e, "Sky", swatches());
            e.core.document.edit.setup_mut().effects.monochrome = true;
            e.view.masking.point_color_view.selected = Some(0);
        },
        open,
    );
    // Every group as it opens on a fresh mask, with Grain under Dehaze.
    drawer_after(
        "mask-panel-grain",
        1150.,
        |e| {
            mask(e, "Sky", vec![]);
            e.core.document.edit.setup_mut().masks[0].adjust.grain = 0.4;
        },
        |_| {},
    );
}

#[test]
fn shots_mask_curve() {
    use crate::app::develop::tools::mask_tool::{MASK_CURVE_SECTION_KEY, MaskTool};
    use crate::app::ui::widgets;
    use crate::color::curve::ToneCurve;

    let drawer_width =
        |name: &str, width: f32, height: f32, setup: fn(&mut Editor, &egui::Context)| {
            shots::shot(
                name,
                egui::Vec2::new(width + 20., height),
                move |e, ctx| {
                    e.core.module = crate::app::Module::Develop;
                    e.view.set_tool(Tool::Mask);
                    setup(e, ctx);
                },
                move |e, ctx| {
                    let fill = crate::app::ui::theme::palette(ctx)
                        .tone(crate::app::ui::design::Tone::WINDOW);
                    egui::Area::new(egui::Id::new("shot-panel"))
                        .fixed_pos(egui::Pos2::ZERO)
                        .show(ctx, |ui| {
                            egui::Frame::side_top_panel(&ctx.global_style())
                                .fill(fill)
                                .show(ui, |ui| {
                                    let size = egui::Vec2::new(width, height);
                                    ui.set_min_size(size);
                                    ui.set_max_size(size);
                                    let _side = widgets::SectionSide::enter(
                                        ui,
                                        widgets::SectionGroup::DevelopRight,
                                    );
                                    let _labels = widgets::LabelColumn::enter(
                                        ui,
                                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                                    );
                                    e.tool_drawer(ui);
                                    e.reconcile_view();
                                });
                        });
                },
            );
        };

    // 1. Collapsed by default between Color and Presence.
    drawer_width("mask-curve-collapsed", WIDTH, 920., |e, ctx| {
        e.core.document.edit.setup_mut().masks = vec![group("Sky", vec![linear()])];
        e.select_mask(Some(0), Some(0));
        MaskTool::set_group_collapsed(ctx, 0, true);
        MaskTool::set_group_collapsed(ctx, 1, true);
    });

    // 2. Expanded RGB linear.
    drawer_width("mask-curve-expanded-linear", WIDTH, 920., |e, ctx| {
        e.core.document.edit.setup_mut().masks = vec![group("Sky", vec![linear()])];
        e.select_mask(Some(0), Some(0));
        MaskTool::set_group_collapsed(ctx, 0, true);
        MaskTool::set_group_collapsed(ctx, 1, true);
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                widgets::expanded_sections_id(),
            )
            .insert(MASK_CURVE_SECTION_KEY.into());
        });
    });

    // 3. Expanded edited S-curve with accent dot, Reset button, and Refine Saturation at 60%.
    drawer_width("mask-curve-edited-s-curve", WIDTH, 920., |e, ctx| {
        let mut sky = group("Sky", vec![linear()]);
        sky.curves.master = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.16], [0.75, 0.84], [1., 1.]],
            ..Default::default()
        };
        sky.curves.refine_saturation = 0.6;
        e.core.document.edit.setup_mut().masks = vec![sky];
        e.select_mask(Some(0), Some(0));
        MaskTool::set_group_collapsed(ctx, 0, true);
        MaskTool::set_group_collapsed(ctx, 1, true);
    });

    // 4. Red channel selected with disabled Refine Saturation + inline note.
    drawer_width("mask-curve-red-channel", WIDTH, 920., |e, ctx| {
        let mut sky = group("Sky", vec![linear()]);
        sky.curves.channels[0] = ToneCurve {
            points: vec![[0., 0.], [0.5, 0.68], [1., 1.]],
            ..Default::default()
        };
        e.core.document.edit.setup_mut().masks = vec![sky];
        e.select_mask(Some(0), Some(0));
        e.view.masking.selected_curve = 1;
        MaskTool::set_group_collapsed(ctx, 0, true);
        MaskTool::set_group_collapsed(ctx, 1, true);
    });

    // 5. Point Curve dropdown open.
    drawer_after(
        "mask-curve-dropdown-open",
        920.,
        |e| {
            let mut sky = group("Sky", vec![linear()]);
            sky.curves.master = crate::presets::curves::BuiltinCurve::MediumContrast.curve();
            e.core.document.edit.setup_mut().masks = vec![sky];
            e.select_mask(Some(0), Some(0));
        },
        |h| {
            MaskTool::set_group_collapsed(&h.ctx, 0, true);
            MaskTool::set_group_collapsed(&h.ctx, 1, true);
            h.run_steps(4);
            use egui_kittest::kittest::Queryable;
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Point Curve")
                .click();
            h.run_steps(4);
        },
    );

    // 6. Narrow drawer width.
    drawer_width("mask-curve-narrow", 260., 920., |e, ctx| {
        let mut sky = group("Sky", vec![linear()]);
        sky.curves.master = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.16], [0.75, 0.84], [1., 1.]],
            ..Default::default()
        };
        e.core.document.edit.setup_mut().masks = vec![sky];
        e.select_mask(Some(0), Some(0));
        MaskTool::set_group_collapsed(ctx, 0, true);
        MaskTool::set_group_collapsed(ctx, 1, true);
    });
}

fn synthetic_depth_bitmap(w: u32, h: u32) -> crate::storage::bitmaps::Bitmap {
    // Bimodal foreground (near ~0.18) and background (far ~0.82) with smooth gradient.
    let mut bytes = Vec::with_capacity((w * h * 2) as usize);
    for y in 0..h {
        let fy = y as f32 / (h - 1).max(1) as f32;
        for x in 0..w {
            let fx = x as f32 / (w - 1).max(1) as f32;
            let dx = fx - 0.5;
            let dy = fy - 0.55;
            let dist = (dx * dx + dy * dy).sqrt();
            let depth = if dist < 0.28 {
                (0.12 + dist * 0.45).clamp(0., 1.)
            } else {
                (0.68 + (1. - fy) * 0.28).clamp(0., 1.)
            };
            let v = (depth * 65_535.0).round() as u16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    crate::storage::bitmaps::Bitmap {
        width: w,
        height: h,
        channels: 1,
        depth: 2,
        data: bytes,
    }
}

#[test]
fn shots_depth_range_panel() {
    let bmp = synthetic_depth_bitmap(64, 48);
    let id = crate::storage::mask_assets::register(bmp).unwrap();
    let depth = crate::model::masks::BitmapMask {
        id,
        width: 64,
        height: 48,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: Some(crate::model::masks::BitmapSource {
            feature: crate::model::masks::FEATURE_DEPTH.into(),
            model: rawmakase_depth::pack::model_provenance(),
            input: "64x48".into(),
        }),
    };
    drawer("mask-panel-depth-range", 680., |e| {
        let comp = MaskComponent::new(MaskShape::DepthRange {
            low: 0.0,
            high: 0.45,
            falloff: [0.0, 0.15],
            depth,
        });
        e.core.document.edit.setup_mut().masks = vec![group("Foreground", vec![comp])];
        e.select_mask(Some(0), Some(0));
    });
    drawer("mask-panel-depth-prompt", 460., |e| {
        // Click "Depth Range" when the model isn't installed in the test dir.
        let tmp = tempfile::tempdir().unwrap();
        e.core.depth_model = crate::app::develop::model_installer::Installer::depth(tmp.keep());
        e.create_mask(crate::app::develop::tools::mask_tool::Kind::Depth, None);
    });
}

#[test]
fn depth_generated_lifecycle_and_reuse() {
    let mut e = Editor::with_context(&egui::Context::default(), None, Default::default(), None);
    let load_id = e.core.document.load_id();
    e.create_mask(crate::app::develop::tools::mask_tool::Kind::Depth, None);
    let (generation, _) = e.core.document.depth_generate.start();

    let bmp = synthetic_depth_bitmap(32, 24);
    let prepared = crate::storage::mask_assets::prepare(bmp).unwrap();
    let depth_id = prepared.id().to_string();
    let generated = crate::app::develop::depth_mask::Generated {
        depth: crate::model::masks::BitmapMask {
            id: depth_id.clone(),
            width: 32,
            height: 24,
            sampling: crate::model::masks::BITMAP_SAMPLING,
            source: Some(crate::model::masks::BitmapSource {
                feature: crate::model::masks::FEATURE_DEPTH.into(),
                model: rawmakase_depth::pack::model_provenance(),
                input: "32x24".into(),
            }),
        },
        map: prepared,
    };

    // Stale generation is ignored and does not create a mask.
    e.depth_generated(load_id, generation + 99, Ok(generated.clone()));
    assert!(e.core.document.edit.recipe().masks.is_empty());

    // Stale load_id is ignored and does not create a mask.
    e.depth_generated(load_id + 1, generation, Ok(generated.clone()));
    assert!(e.core.document.edit.recipe().masks.is_empty());

    // Matching load_id + generation publishes the depth map and creates one DepthRange mask.
    e.depth_generated(load_id, generation, Ok(generated));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(matches!(
        &e.core.document.edit.recipe().masks[0].components[0].shape,
        MaskShape::DepthRange { depth, .. } if depth.id == depth_id
    ));
    assert!(crate::storage::mask_assets::resolve_depth(&depth_id).is_ok());

    // Requesting a second Depth Range mask on the same photo reuses the existing depth map immediately.
    let tmp = tempfile::tempdir().unwrap();
    e.core.depth_model = crate::app::develop::model_installer::Installer::depth(tmp.keep());
    e.create_mask(crate::app::develop::tools::mask_tool::Kind::Depth, None);
    assert_eq!(e.core.document.edit.recipe().masks.len(), 2);
    assert!(matches!(
        &e.core.document.edit.recipe().masks[1].components[0].shape,
        MaskShape::DepthRange { depth, .. } if depth.id == depth_id
    ));

    // Regenerating updates the depth map in place while keeping the range, falloff and invert.
    e.change_edit(None, |r| {
        let comp = &mut r.masks[0].components[0];
        comp.invert = true;
        if let MaskShape::DepthRange {
            low, high, falloff, ..
        } = &mut comp.shape
        {
            *low = 0.25;
            *high = 0.75;
            *falloff = [0.05, 0.1];
        }
    });
    e.regenerate_depth_mask(0, 0);
    let (regen_gen, _) = e.core.document.depth_generate.start();
    let bmp2 = synthetic_depth_bitmap(40, 30);
    let prepared2 = crate::storage::mask_assets::prepare(bmp2).unwrap();
    let depth_id2 = prepared2.id().to_string();
    assert_ne!(depth_id2, depth_id);
    let generated2 = crate::app::develop::depth_mask::Generated {
        depth: crate::model::masks::BitmapMask {
            id: depth_id2.clone(),
            width: 40,
            height: 30,
            sampling: crate::model::masks::BITMAP_SAMPLING,
            source: Some(crate::model::masks::BitmapSource {
                feature: crate::model::masks::FEATURE_DEPTH.into(),
                model: rawmakase_depth::pack::model_provenance(),
                input: "40x30".into(),
            }),
        },
        map: prepared2,
    };
    e.depth_generated(load_id, regen_gen, Ok(generated2));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 2);
    let comp = &e.core.document.edit.recipe().masks[0].components[0];
    assert!(comp.invert);
    match &comp.shape {
        MaskShape::DepthRange {
            low,
            high,
            falloff,
            depth,
        } => {
            assert_eq!((*low, *high, *falloff), (0.25, 0.75, [0.05, 0.1]));
            assert_eq!(depth.id, depth_id2);
            assert_eq!((depth.width, depth.height), (40, 30));
        }
        other => panic!("expected DepthRange, got {other:?}"),
    }

    // Leaving Masking mid-generation clears the pending target so a late result
    // neither creates an unsolicited mask nor leaks its prepared asset.
    e.regenerate_depth_mask(0, 0);
    let (left_gen, _) = e.core.document.depth_generate.start();
    e.view.masking.left();
    let bmp3 = synthetic_depth_bitmap(20, 16);
    let prepared3 = crate::storage::mask_assets::prepare(bmp3).unwrap();
    let depth_id3 = prepared3.id().to_string();
    let generated3 = crate::app::develop::depth_mask::Generated {
        depth: crate::model::masks::BitmapMask {
            id: depth_id3.clone(),
            width: 20,
            height: 16,
            sampling: crate::model::masks::BITMAP_SAMPLING,
            source: None,
        },
        map: prepared3,
    };
    e.depth_generated(load_id, left_gen, Ok(generated3));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 2);
    assert!(crate::storage::mask_assets::resolve_depth(&depth_id3).is_err());

    // Deleting the target mask while regenerating drops the result and discards its asset.
    e.regenerate_depth_mask(0, 0);
    let (del_gen, _) = e.core.document.depth_generate.start();
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    let bmp4 = synthetic_depth_bitmap(24, 18);
    let prepared4 = crate::storage::mask_assets::prepare(bmp4).unwrap();
    let depth_id4 = prepared4.id().to_string();
    let generated4 = crate::app::develop::depth_mask::Generated {
        depth: crate::model::masks::BitmapMask {
            id: depth_id4.clone(),
            width: 24,
            height: 18,
            sampling: crate::model::masks::BITMAP_SAMPLING,
            source: None,
        },
        map: prepared4,
    };
    e.depth_generated(load_id, del_gen, Ok(generated4));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(crate::storage::mask_assets::resolve_depth(&depth_id4).is_err());
}
