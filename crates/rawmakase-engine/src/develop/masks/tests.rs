use super::local::slot;
use super::*;
use crate::model::masks::{BrushStroke, LocalAdjust, MaskComponent, MaskGroup, MaskOp, MaskShape};
use crate::model::recipe::Recipe;
use crate::{camera_data::CameraImage, develop::Geometry};
use rawmakase_cancel::Cancel;
use std::sync::Arc;

fn image(width: u32, height: u32) -> CameraImage {
    CameraImage {
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                let (x, y) = ((i % width) as f32, (i / width) as f32);
                let v = 0.05 + 0.4 * x / width as f32 + 0.05 * (y * 0.2).sin();
                [v * 1.1, v, v * 0.8]
            })
            .collect(),
        metadata: crate::camera_data::Metadata {
            width,
            height,
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    }
}
fn group(components: Vec<MaskComponent>) -> MaskGroup {
    MaskGroup {
        components,
        adjust: LocalAdjust {
            exposure: 1.,
            ..Default::default()
        },
        ..Default::default()
    }
}
/// Weights of one mask over the whole `w` × `h` image, row by row.
fn weights(im: &CameraImage, m: MaskGroup, range: Option<&crate::rendered::Rendered>) -> Vec<f32> {
    let r = Recipe::default();
    let g = Geometry::new(im, &r, 0);
    let masks = [m];
    let weigher = Weigher::new(im, &masks, Selection::One(0)).unwrap();
    let w = weigher.weights(im, &r, &g, [0, 0, g.width, g.height], range);
    w.data.iter().map(|v| *v as f32 / 255.).collect()
}
#[test]
fn linear_gradient_fades_from_start_to_end() {
    let im = image(200, 100);
    let w = weights(
        &im,
        group(vec![MaskComponent::new(MaskShape::Linear {
            from: [0.25, 0.5],
            to: [0.75, 0.5],
        })]),
        None,
    );
    let at = |x: usize| w[50 * 200 + x];
    assert_eq!(at(10), 1.);
    assert_eq!(at(190), 0.);
    assert!((at(100) - 0.5).abs() < 0.02, "{}", at(100));
    // Smooth, monotone transition.
    assert!((50..150).all(|x| at(x + 1) <= at(x)));
    assert!(at(55) > 0.98 && at(145) < 0.02);
}
/// LRTimelapse carries its deflicker and Holy Grail exposure in a linear
/// gradient that lies wholly above the frame ("#LRT internal use", full at
/// y = -0.3, zero at y = -0.31), so that it covers every pixel at full
/// strength. Turned the other way it covers none.
#[test]
fn linear_gradient_outside_the_frame_covers_all_of_it_or_none() {
    let im = image(200, 100);
    let covers = |from: [f32; 2], to: [f32; 2]| {
        weights(
            &im,
            group(vec![MaskComponent::new(MaskShape::Linear { from, to })]),
            None,
        )
    };
    assert!(covers([0.5, -0.3], [0.5, -0.31]).iter().all(|w| *w == 1.));
    assert!(covers([0.5, -0.31], [0.5, -0.3]).iter().all(|w| *w == 0.));
}
#[test]
fn radial_gradient_feathers_within_its_edge_and_rotates() {
    let im = image(200, 200);
    let radial = |feather: f32, angle: f32| {
        group(vec![MaskComponent::new(MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.3, 0.1],
            angle,
            feather,
        })])
    };
    let w = weights(&im, radial(0.5, 0.), None);
    let at = |w: &[f32], x: usize, y: usize| w[y * 200 + x];
    assert_eq!(at(&w, 100, 100), 1.);
    // Half the radius is solid, the outer half fades.
    assert_eq!(at(&w, 125, 100), 1.);
    assert!(at(&w, 145, 100) > 0. && at(&w, 145, 100) < 1.);
    assert_eq!(at(&w, 165, 100), 0.);
    assert_eq!(at(&w, 100, 125), 0.);
    let hard = weights(&im, radial(0., 0.), None);
    assert_eq!(at(&hard, 155, 100), 1.);
    assert_eq!(at(&hard, 162, 100), 0.);
    // Turned by 90°, the long axis is vertical.
    let turned = weights(&im, radial(0., 90.), None);
    assert_eq!(at(&turned, 100, 150), 1.);
    assert_eq!(at(&turned, 150, 100), 0.);
}
#[test]
fn components_combine_and_invert() {
    let im = image(100, 100);
    let left = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.4, 0.5],
            to: [0.41, 0.5],
        })
    };
    let top = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.4],
            to: [0.5, 0.41],
        })
    };
    let at = |w: &[f32], x: usize, y: usize| w[y * 100 + x];
    let with = |op: MaskOp| MaskComponent { op, ..top() };
    let add = weights(&im, group(vec![left(), with(MaskOp::Add)]), None);
    let sub = weights(&im, group(vec![left(), with(MaskOp::Subtract)]), None);
    let int = weights(&im, group(vec![left(), with(MaskOp::Intersect)]), None);
    // Quadrants: (left, top) = (20, 20); left only = (20, 80); top only = (80, 20).
    assert_eq!(
        [
            at(&add, 20, 20),
            at(&add, 20, 80),
            at(&add, 80, 20),
            at(&add, 80, 80)
        ],
        [1., 1., 1., 0.]
    );
    assert_eq!(
        [at(&sub, 20, 20), at(&sub, 20, 80), at(&sub, 80, 20)],
        [0., 1., 0.]
    );
    assert_eq!(
        [at(&int, 20, 20), at(&int, 20, 80), at(&int, 80, 20)],
        [1., 0., 0.]
    );
    let mut inverted = group(vec![MaskComponent {
        invert: true,
        opacity: 0.5,
        ..left()
    }]);
    let w = weights(&im, inverted.clone(), None);
    assert!((at(&w, 80, 50) - 0.5).abs() < 0.01 && at(&w, 20, 50) == 0.);
    inverted.invert = true;
    let w = weights(&im, inverted, None);
    assert!((at(&w, 80, 50) - 0.5).abs() < 0.01 && at(&w, 20, 50) == 1.);
}

#[test]
fn components_added_to_an_inverted_mask_act_on_the_visible_mask() {
    let im = image(100, 100);
    let left = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.4, 0.5],
            to: [0.41, 0.5],
        })
    };
    let top = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.4],
            to: [0.5, 0.41],
        })
    };
    let soft_top = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.0],
            to: [0.5, 1.0],
        })
    };
    let bottom_right = || {
        MaskComponent::new(MaskShape::Radial {
            center: [0.8, 0.8],
            radii: [0.15, 0.15],
            angle: 0.,
            feather: 0.,
        })
    };
    let at = |w: &[f32], x: usize, y: usize| w[y * 100 + x];

    // 1. Single component, inverted, then Add / Subtract / Intersect.
    let mut base = group(vec![left()]);
    base.invert = true;
    for (op, expected) in [
        // Visible mask before adding `top` is right half: (80, 20)=1, (80, 80)=1, (20, 20)=0, (20, 80)=0.
        (MaskOp::Add, [1., 0., 1., 1.]),
        (MaskOp::Subtract, [0., 0., 0., 1.]),
        (MaskOp::Intersect, [0., 0., 1., 0.]),
    ] {
        let mut g = base.clone();
        g.add_component(MaskComponent { op, ..top() }).unwrap();
        let w = weights(&im, g, None);
        assert_eq!(
            [
                at(&w, 20, 20),
                at(&w, 20, 80),
                at(&w, 80, 20),
                at(&w, 80, 80)
            ],
            expected,
            "single-component inverted + {op:?}"
        );
    }

    // 2. Multi-component Add (left + top), inverted -> visible is bottom-right (80, 80) only.
    // Adding `top` should select (20, 20), (80, 20) and (80, 80), leaving (20, 80) at 0.
    let mut multi_add = group(vec![left(), top()]);
    multi_add.invert = true;
    multi_add.add_component(top()).unwrap();
    let w = weights(&im, multi_add, None);
    assert_eq!(
        [
            at(&w, 20, 20),
            at(&w, 20, 80),
            at(&w, 80, 20),
            at(&w, 80, 80)
        ],
        [1., 0., 1., 1.],
        "multi-add inverted + Add"
    );

    // 3. Multi-component Subtract with soft feather: (left - soft_top), inverted, then Add bottom_right.
    // At (20, 50), left = 1 and soft_top = 0.5, so before invert m = 0.5; inverted is 0.5.
    // At (80, 80), left = 0, so inverted is 1.0.
    // Adding bottom_right must preserve the exact feathered weight 0.5 at (20, 50)
    // and add coverage where bottom_right hits, while subtracting bottom_right removes it.
    let mut sub_base = group(vec![
        left(),
        MaskComponent {
            op: MaskOp::Subtract,
            ..soft_top()
        },
    ]);
    sub_base.invert = true;
    let before = weights(&im, sub_base.clone(), None);
    assert!((at(&before, 20, 50) - 0.5).abs() < 0.02);
    assert_eq!(at(&before, 80, 80), 1.);

    let mut sub_then_sub = sub_base;
    sub_then_sub
        .add_component(MaskComponent {
            op: MaskOp::Subtract,
            ..bottom_right()
        })
        .unwrap();
    let after = weights(&im, sub_then_sub, None);
    assert!(
        (at(&after, 20, 50) - 0.5).abs() < 0.02,
        "feathered inverted weight at (20, 50) must stay 0.5, got {}",
        at(&after, 20, 50)
    );
    assert_eq!(
        at(&after, 80, 80),
        0.,
        "subtracting bottom_right from the visible inverted mask must remove (80, 80)"
    );
}
/// Removing the first part of an inverted mask that gained a part keeps
/// what the other parts show: the part after it, an Intersect once the
/// inversion was folded in, adds again rather than selecting nothing.
#[test]
fn removing_the_first_part_after_folding_an_inversion_keeps_the_rest() {
    let im = image(100, 100);
    let left = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.4, 0.5],
            to: [0.41, 0.5],
        })
    };
    let top = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.4],
            to: [0.5, 0.41],
        })
    };
    let bottom_right = || {
        MaskComponent::new(MaskShape::Radial {
            center: [0.8, 0.8],
            radii: [0.15, 0.15],
            angle: 0.,
            feather: 0.,
        })
    };
    let at = |w: &[f32], x: usize, y: usize| w[y * 100 + x];
    let mut g = group(vec![left(), top()]);
    g.invert = true;
    g.add_component(bottom_right()).unwrap();
    g.remove_component(0);
    // What is left is `top` inverted (the bottom half) and `bottom_right`.
    let w = weights(&im, g, None);
    assert_eq!(
        [
            at(&w, 20, 20),
            at(&w, 20, 80),
            at(&w, 80, 20),
            at(&w, 80, 80)
        ],
        [0., 1., 0., 1.]
    );
}
#[test]
fn brush_strokes_build_up_to_density_and_erase() {
    let im = image(200, 100);
    let stroke = |points: Vec<[f32; 2]>, flow: f32, density: f32, erase: bool| BrushStroke {
        points: points.into(),
        radius: 0.05,
        feather: 0.,
        flow,
        density,
        erase,
        auto_mask: false,
    };
    let line = vec![[0.2, 0.5], [0.8, 0.5]];
    let brush = |strokes| group(vec![MaskComponent::new(MaskShape::Brush { strokes })]);
    let at = |w: &[f32], x: usize, y: usize| w[y * 200 + x];
    let full = weights(&im, brush(vec![stroke(line.clone(), 1., 1., false)]), None);
    assert!(at(&full, 100, 50) > 0.99 && at(&full, 100, 80) == 0.);
    let half = weights(&im, brush(vec![stroke(line.clone(), 0.5, 1., false)]), None);
    assert!((at(&half, 100, 50) - 0.5).abs() < 0.02);
    let twice = weights(
        &im,
        brush(vec![
            stroke(line.clone(), 0.5, 1., false),
            stroke(line.clone(), 0.5, 1., false),
        ]),
        None,
    );
    assert!((at(&twice, 100, 50) - 0.75).abs() < 0.02);
    let capped = weights(
        &im,
        brush(vec![
            stroke(line.clone(), 0.5, 0.6, false),
            stroke(line.clone(), 0.5, 0.6, false),
        ]),
        None,
    );
    assert!((at(&capped, 100, 50) - 0.6).abs() < 0.02);
    let erased = weights(
        &im,
        brush(vec![
            stroke(line, 1., 1., false),
            stroke(vec![[0.5, 0.2], [0.5, 0.8]], 1., 1., true),
        ]),
        None,
    );
    assert!(at(&erased, 100, 50) < 0.01 && at(&erased, 60, 50) > 0.99);
}
#[test]
fn auto_mask_stops_at_edges() {
    // Dark left half, bright right half; a stroke along the middle with Auto Mask.
    let mut im = image(200, 100);
    for (i, p) in im.pixels.iter_mut().enumerate() {
        *p = if i % 200 < 100 { [0.05; 3] } else { [0.6; 3] };
    }
    let stroke = BrushStroke {
        points: vec![[0.4, 0.5], [0.45, 0.5]].into(),
        radius: 0.1,
        feather: 0.,
        flow: 1.,
        density: 1.,
        erase: false,
        auto_mask: true,
    };
    let w = weights(
        &im,
        group(vec![MaskComponent::new(MaskShape::Brush {
            strokes: vec![stroke],
        })]),
        None,
    );
    assert!(w[50 * 200 + 90] > 0.99);
    assert!(w[50 * 200 + 110] < 0.01);
}
/// Entire Image covers every pixel without developed colors, and combines as
/// any other component: Subtract takes a shape out of it, Intersect keeps the
/// mask as it was, and inverted it covers nothing.
#[test]
fn entire_image_covers_every_pixel_and_combines() {
    let im = image(200, 100);
    let entire = || MaskComponent::new(MaskShape::EntireImage);
    let radial = || {
        MaskComponent::new(MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.2, 0.2],
            angle: 0.,
            feather: 0.5,
        })
    };
    let all = |w: Vec<f32>, v: f32| w.len() == 200 * 100 && w.iter().all(|w| *w == v);
    assert!(all(weights(&im, group(vec![entire()]), None), 1.));
    let inverted = MaskComponent {
        invert: true,
        ..entire()
    };
    assert!(all(weights(&im, group(vec![inverted]), None), 0.));
    let with = |first: MaskComponent, op, second: MaskComponent| {
        weights(
            &im,
            group(vec![first, MaskComponent { op, ..second }]),
            None,
        )
    };
    let alone = weights(&im, group(vec![radial()]), None);
    let cut = with(entire(), MaskOp::Subtract, radial());
    assert!(
        cut.iter()
            .zip(&alone)
            .all(|(c, a)| (c - (1. - a)).abs() < 0.005)
    );
    assert_eq!((cut[50 * 200 + 100], cut[0]), (0., 1.));
    assert_eq!(with(radial(), MaskOp::Intersect, entire()), alone);
    assert!(all(with(radial(), MaskOp::Add, entire()), 1.));
}
/// Weights of `m` over the whole image, with brush rasters from `cache`.
fn cached_weights(im: &Arc<CameraImage>, m: &MaskGroup, cache: &mut RasterCache) -> Vec<f32> {
    let r = Recipe::default();
    let g = Geometry::new(im, &r, 0);
    let masks = [m.clone()];
    let weigher = Weigher::cached(im, &masks, Selection::One(0), Some(cache)).unwrap();
    let w = weigher.weights(im, &r, &g, [0, 0, g.width, g.height], None);
    w.data.iter().map(|v| *v as f32 / 255.).collect()
}
fn brush(auto_mask: bool) -> MaskGroup {
    group(vec![MaskComponent::new(MaskShape::Brush {
        strokes: vec![BrushStroke {
            points: vec![[0.3, 0.5], [0.7, 0.5]].into(),
            radius: 0.1,
            feather: 0.5,
            flow: 1.,
            density: 1.,
            erase: false,
            auto_mask,
        }],
    })])
}
#[test]
fn cached_brushes_follow_the_photos_proportions() {
    let mut cache = RasterCache::default();
    let m = brush(false);
    let wide = Arc::new(image(200, 100));
    let tall = Arc::new(image(100, 200));
    let _ = cached_weights(&wide, &m, &mut cache);
    // The same strokes pasted onto a portrait photo.
    assert_eq!(
        cached_weights(&tall, &m, &mut cache),
        weights(&tall, m.clone(), None)
    );
}
/// Dark left of `edge` (a fraction of the width), bright right of it.
fn split(width: u32, height: u32, edge: f32) -> CameraImage {
    let mut im = image(width, height);
    for (i, p) in im.pixels.iter_mut().enumerate() {
        let x = (i as u32 % width) as f32 / width as f32;
        *p = if x < edge { [0.05; 3] } else { [0.6; 3] };
    }
    im
}
#[test]
fn cached_auto_masks_follow_retouched_images() {
    let mut cache = RasterCache::default();
    let m = brush(true);
    let before = Arc::new(split(200, 100, 0.5));
    let first = cached_weights(&before, &m, &mut cache);
    assert_eq!(first, weights(&before, m.clone(), None));
    // A retouch replaces the image, which may reuse the old one's memory.
    drop(before);
    let after = Arc::new(split(200, 100, 0.6));
    let second = cached_weights(&after, &m, &mut cache);
    assert_eq!(second, weights(&after, m.clone(), None));
    assert_ne!(first, second);
}
#[test]
fn cached_auto_masks_follow_the_pyramid_level() {
    let mut cache = RasterCache::default();
    let m = brush(true);
    let fit = Arc::new(split(100, 50, 0.55));
    let full = Arc::new(split(200, 100, 0.5));
    for level in [&fit, &full, &fit] {
        assert_eq!(
            cached_weights(level, &m, &mut cache),
            weights(level, m.clone(), None)
        );
    }
    // Back at Fit, its raster came from the cache.
    assert_eq!(cache.len(), 2);
}
#[test]
fn ranges_use_the_developed_colors() {
    let im = image(100, 10);
    let developed = crate::rendered::Rendered {
        width: 100,
        height: 10,
        pixels: (0..1000)
            .map(|i| {
                let x = (i % 100) as f32 / 100.;
                if x < 0.5 { [x, x, x] } else { [0.9, 0.2, 0.2] }
            })
            .collect(),
    };
    let lum = weights(
        &im,
        group(vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.,
            high: 0.4,
            falloff: [0., 0.],
        })]),
        Some(&developed),
    );
    assert_eq!(lum[5 * 100 + 5], 1.);
    assert_eq!(lum[5 * 100 + 45], 0.);
    let red = super::range::oklab([0.9, 0.2, 0.2]);
    let color = weights(
        &im,
        group(vec![MaskComponent::new(MaskShape::ColorRange {
            samples: vec![crate::model::masks::ColorSample::point(red)],
            amount: 0.5,
        })]),
        Some(&developed),
    );
    assert_eq!(color[5 * 100 + 80], 1.);
    assert_eq!(color[5 * 100 + 20], 0.);
}
/// A mask covering the whole photo renders like the same global change where Camera Raw
/// renders them alike: Shadows, Highlights, Dehaze, Clarity and Contrast. (A mask's
/// Exposure keeps the photo's white point, and its Whites and Blacks are curves of
/// their own: `exposure_of_a_mask_scales_the_scene_as_the_global_slider_does` and
/// `scene_tone::global`.)
#[test]
fn full_frame_mask_equals_the_global_slider() {
    let im = image(120, 80);
    let everywhere = || {
        MaskComponent::new(MaskShape::Linear {
            from: [0., -3.],
            to: [0., -2.9],
        })
    };
    let everywhere = MaskComponent {
        invert: true,
        ..everywhere()
    };
    let base = Recipe::with_profiles(&im.metadata, &[]);
    for (local, global) in [
        (
            LocalAdjust {
                shadows: 0.5,
                highlights: -0.4,
                ..Default::default()
            },
            // A mask's Shadows and Highlights are the global sliders through Camera Raw's
            // mask curve.
            Recipe {
                shadows: crate::develop::masks::local::mask_tone(0.5),
                highlights: crate::develop::masks::local::mask_tone(-0.4),
                ..base.clone()
            },
        ),
        (
            LocalAdjust {
                dehaze: 0.4,
                clarity: 0.3,
                ..Default::default()
            },
            Recipe {
                effects: crate::model::effects::Effects {
                    dehaze: 0.4,
                    clarity: 0.3,
                    ..base.effects.clone()
                },
                ..base.clone()
            },
        ),
        (
            LocalAdjust {
                contrast: 0.45,
                ..Default::default()
            },
            Recipe {
                contrast: 0.45,
                ..base.clone()
            },
        ),
    ] {
        let masked = Recipe {
            masks: vec![MaskGroup {
                components: vec![everywhere.clone()],
                adjust: local,
                ..Default::default()
            }],
            ..base.clone()
        };
        let a = crate::develop::render(&im, &masked.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let b = crate::develop::render(&im, &global.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max = a
            .pixels
            .iter()
            .flatten()
            .zip(b.pixels.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .fold(0., f32::max);
        // Local contrast skips the global curve's monotone clean-up of measurement
        // noise, so it differs slightly; the rest is exact.
        assert!(max < 3e-3, "{local:?}: {max}");
    }
}
/// Black adaptation follows Shadows only where a mask contributes, including a
/// mask cancelling a positive global adjustment (a mask's −50 is the global −59, through
/// Camera Raw's mask curve). Camera Raw full-frame probes match global Shadows with both
/// Auto and None default-black rendering.
#[test]
fn masked_shadows_adapts_black_locally_and_can_cancel_global_shadows() {
    use crate::develop::masks::local::mask_tone;
    let im = image(120, 80);
    let base = Recipe::with_profiles(&im.metadata, &[]);
    for (global, local) in [
        (0., 1.),
        (0.5, -0.5),
        (mask_tone(0.5), -0.5),
        (0., 0.37),
        (0., -1.),
        (-0.5, -0.3),
        (-0.5, 0.5),
        (0.3, -0.67),
    ] {
        let recipe = Recipe {
            shadows: global,
            ..base.clone()
        };
        let mask = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.4, 0.],
                to: [0.6, 0.],
            })],
            adjust: LocalAdjust {
                shadows: local,
                ..Default::default()
            },
            ..Default::default()
        };
        let masked = Recipe {
            masks: vec![mask],
            ..recipe.clone()
        };
        // A mask's Shadows adds to the global slider through Camera Raw's mask curve.
        let combined = Recipe {
            shadows: global + mask_tone(local),
            ..base.clone()
        };
        let a = crate::develop::render(&im, &masked.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let b = crate::develop::render(&im, &recipe.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let c =
            crate::develop::render(&im, &combined.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        for y in 0..80 {
            for x in [10, 110] {
                let i = y * 120 + x;
                // Linear masks are full before `from`, zero after `to`.
                let expected = if x == 10 { &c } else { &b };
                let difference = a.pixels[i]
                    .iter()
                    .zip(expected.pixels[i])
                    .map(|(v, w)| (v - w).abs())
                    .fold(0., f32::max);
                assert!(
                    difference < 3e-3,
                    "global {global}, local {local}, x {x}: {difference}"
                );
            }
        }
    }
}
/// The scene a full-frame mask's Exposure leaves the scene tone stage is the global
/// Exposure's: only the white point stays the photo's, as in Camera Raw.
#[test]
fn exposure_of_a_mask_scales_the_scene_as_the_global_slider_does() {
    let im = image(120, 80);
    let base = Recipe::with_profiles(&im.metadata, &[]);
    let everywhere = MaskComponent {
        invert: true,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0., -3.],
            to: [0., -2.9],
        })
    };
    let masked = Recipe {
        masks: vec![MaskGroup {
            components: vec![everywhere],
            adjust: LocalAdjust {
                exposure: 0.8,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..base.clone()
    };
    let global = Recipe {
        exposure: 0.8,
        ..base
    };
    let scene = |r: &Recipe| {
        crate::develop::quality::render_stage(
            &im,
            r,
            crate::develop::quality::Stage::SceneInput,
            Cancel::NEVER,
        )
        .unwrap()
    };
    let (a, b) = (scene(&masked), scene(&global));
    let max = a
        .pixels
        .iter()
        .flatten()
        .zip(b.pixels.iter().flatten())
        .map(|(x, y)| (x - y).abs() / y.abs().max(1e-3))
        .fold(0., f32::max);
    assert!(max < 1e-4, "{max}");
}
/// A mask's Exposure must not shift a pixel away from the pre-mask map's base level
/// when Shadows/Highlights reads `LocalToneMap::base`: on a dark patch well under the
/// white curve, a mask with Exposure +2 and Shadows +100 lifts by the same factor over
/// Exposure +2 alone as Shadows +100 alone lifts over default.
#[test]
fn mask_exposure_keeps_shadows_base_on_the_measured_map() {
    let mut im = image(120, 80);
    // Dark left half (0.02), bright right half (2.0), plus a tiny 0.0001 anchor so
    // default black is negligible on both 0.02 and 0.08, and 0.08 * lift at Shadows +25
    // stays well under the white shoulder.
    for y in 0..80usize {
        for x in 0..120usize {
            let v = if y < 2 && x < 20 {
                0.0001
            } else if x < 60 {
                0.02
            } else {
                2.0
            };
            im.pixels[y * 120 + x] = [v; 3];
        }
    }
    let base = Recipe::with_profiles(&im.metadata, &[]);
    let everywhere = || MaskComponent {
        invert: true,
        ..MaskComponent::new(MaskShape::Linear {
            from: [0., -3.],
            to: [0., -2.9],
        })
    };
    let masked_both = Recipe {
        masks: vec![MaskGroup {
            components: vec![everywhere()],
            adjust: LocalAdjust {
                exposure: 2.,
                shadows: 0.25,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..base.clone()
    };
    let masked_exp = Recipe {
        masks: vec![MaskGroup {
            components: vec![everywhere()],
            adjust: LocalAdjust {
                exposure: 2.,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..base.clone()
    };
    // A mask's Shadows is the global slider through Camera Raw's mask curve.
    let global_sh = Recipe {
        shadows: crate::develop::masks::local::mask_tone(0.25),
        ..base.clone()
    };
    let out = |r: &Recipe| {
        crate::develop::quality::render_stage(
            &im,
            r,
            crate::develop::quality::Stage::SceneOutput,
            Cancel::NEVER,
        )
        .unwrap()
    };
    let r_both = out(&masked_both);
    let r_exp = out(&masked_exp);
    let g_sh = out(&global_sh);
    let g_def = out(&base);
    // Centre of the dark half: linear ProPhoto output of the scene tone stage.
    let i = 40 * 120 + 25;
    let ratio_masked = (r_both.pixels[i][1] / r_exp.pixels[i][1]).log2();
    let ratio_global = (g_sh.pixels[i][1] / g_def.pixels[i][1]).log2();
    // Both read the same pre-mask base level; a ~0.02 EV residual remains from the
    // global tone curve's slight nonlinearity between 0.02 and 0.08 (pre-fix error was
    // >0.5 EV when mask Exposure +2 shifted the local-tone base level).
    assert!(
        (ratio_masked - ratio_global).abs() < 0.03,
        "mask Exposure shifted Shadows lift: masked {ratio_masked:+.3} EV vs global {ratio_global:+.3} EV"
    );
}
#[test]
fn partial_masks_blend_and_amount_scales() {
    let im = image(120, 80);
    let base = Recipe::with_profiles(&im.metadata, &[]);
    let left_half = MaskComponent::new(MaskShape::Linear {
        from: [0.49, 0.5],
        to: [0.51, 0.5],
    });
    let mut r = base.clone();
    r.masks.push(MaskGroup {
        components: vec![left_half],
        adjust: LocalAdjust {
            exposure: 1.,
            ..Default::default()
        },
        amount: 0.5,
        ..Default::default()
    });
    // Compared where Exposure acts: the scene tone stage's input.
    let scene = |r: &Recipe| {
        crate::develop::quality::render_stage(
            &im,
            r,
            crate::develop::quality::Stage::SceneInput,
            Cancel::NEVER,
        )
        .unwrap()
    };
    let masked = scene(&r);
    let plain = scene(&base);
    let half = scene(&Recipe {
        exposure: 0.5,
        ..base
    });
    let at = |im: &crate::rendered::Rendered, x: usize| im.pixels[40 * 120 + x][1];
    assert!((at(&masked, 20) / at(&half, 20) - 1.).abs() < 1e-4);
    assert!((at(&masked, 100) / at(&plain, 100) - 1.).abs() < 1e-4);
    let _ = slot::EXPOSURE;
}

fn register(width: u32, height: u32, data: Vec<u8>) -> (String, MaskShape) {
    use rawmakase_model::storage::{bitmaps::Bitmap, mask_assets};
    let id = mask_assets::register(Bitmap {
        width,
        height,
        channels: 1,
        depth: 1,
        data,
    })
    .unwrap();
    let shape = MaskShape::Bitmap(crate::model::masks::BitmapMask {
        id: id.clone(),
        width,
        height,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: None,
    });
    (id, shape)
}
#[test]
fn a_bitmap_component_samples_its_raster_over_the_image_frame() {
    let im = image(200, 100);
    // Left half unselected, right half selected, a soft step between the centres.
    let (_, shape) = register(2, 1, vec![0, 255]);
    let w = weights(&im, group(vec![MaskComponent::new(shape.clone())]), None);
    let at = |x: usize, y: usize| w[y * 200 + x];
    assert!(
        at(10, 50) < 0.01 && at(190, 50) > 0.99,
        "{} {}",
        at(10, 50),
        at(190, 50)
    );
    // Pixel centres of the raster sit at a quarter and three quarters of the width.
    assert!((at(100, 50) - 0.5).abs() < 0.02);
    assert!((at(50, 20) - 0.).abs() < 0.01 && (at(150, 20) - 1.).abs() < 0.01);
    // Inverted as a component, it is the complement inside the frame.
    let mut inverted = MaskComponent::new(shape.clone());
    inverted.invert = true;
    let v = weights(&im, group(vec![inverted]), None);
    for (a, b) in w.iter().zip(&v) {
        assert!((a + b - 1.).abs() < 0.01, "{a} {b}");
    }
    // Opacity and Subtract compose like any component.
    let mut half = MaskComponent::new(shape.clone());
    half.opacity = 0.5;
    let h = weights(&im, group(vec![half]), None);
    assert!((h[50 * 200 + 190] - 0.5).abs() < 0.01);
    let mut cut = MaskComponent::new(shape);
    cut.op = MaskOp::Subtract;
    let none = weights(
        &im,
        group(vec![
            MaskComponent::new(MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [4., 4.],
                angle: 0.,
                feather: 0.,
            }),
            cut,
        ]),
        None,
    );
    assert!(none[50 * 200 + 190] < 0.01 && none[50 * 200 + 10] > 0.99);
}
#[test]
fn an_inverted_bitmap_of_full_coverage_is_empty() {
    let (_, shape) = register(2, 2, vec![255; 4]);
    let mut inverted = MaskComponent::new(shape);
    inverted.invert = true;
    // Inverted full coverage is empty everywhere in the frame.
    let im = image(60, 40);
    let w = weights(&im, group(vec![inverted]), None);
    assert!(w.iter().all(|v| *v < 0.01));
}
/// A raster can leave the store after an export's first check of it: weighing
/// then fails rather than leaving the mask, or a part of it, out.
#[test]
fn weighing_a_mask_whose_raster_cannot_be_read_is_an_error() {
    let im = image(60, 40);
    let gone = crate::model::masks::BitmapMask {
        id: format!("sha256:{}", "ab".repeat(32)),
        width: 2,
        height: 2,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: None,
    };
    let (_, stored) = register(2, 2, vec![255; 4]);
    let MaskShape::Bitmap(mut resized) = stored else {
        unreachable!()
    };
    resized.width = 3;
    for (shape, why) in [
        (MaskShape::Bitmap(gone.clone()), "missing"),
        (MaskShape::Bitmap(resized), "damaged"),
        (
            MaskShape::DepthRange {
                low: 0.,
                high: 0.5,
                falloff: [0., 0.1],
                depth: gone,
            },
            "missing",
        ),
    ] {
        let masks = [group(vec![MaskComponent::new(shape)])];
        let filters = crate::develop::filters::ResolvedFilters::none();
        for selection in [Selection::One(0), Selection::Active(&filters)] {
            let error = Weigher::new(&im, &masks, selection).err().unwrap();
            assert!(error.to_string().contains(why), "{error}");
        }
    }
}
#[test]
fn rendering_a_mask_whose_raster_is_missing_is_an_error_not_an_empty_mask() {
    let im = image(60, 40);
    let missing = MaskShape::Bitmap(crate::model::masks::BitmapMask {
        id: format!("sha256:{}", "ef".repeat(32)),
        width: 2,
        height: 2,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: None,
    });
    let mut r = Recipe {
        masks: vec![group(vec![MaskComponent::new(missing)])],
        ..Default::default()
    };
    let error = crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(error.to_string().contains("missing"), "{error}");
    // A stored raster of another size than the mask describes is as bad as a missing one.
    let (_, other) = register(3, 2, vec![255; 6]);
    let MaskShape::Bitmap(mut described) = other else {
        unreachable!()
    };
    described.width = 2;
    described.height = 3;
    r.masks[0].components[0].shape = MaskShape::Bitmap(described);
    let error = crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(error.to_string().contains("damaged"), "{error}");
    // Hidden, the mask is not rendered and needs nothing.
    r.masks[0].hidden = true;
    assert!(crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER).is_ok());
    // And its raster, once provided, renders.
    let (_, shape) = register(2, 2, vec![255; 4]);
    r.masks[0].hidden = false;
    r.masks[0].components[0].shape = shape;
    assert!(crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER).is_ok());
}

#[test]
fn depth_range_selects_depth_band_with_falloff_and_rejects_missing_depth_map() {
    let im = image(60, 40);
    // Horizontal depth ramp: left = Near (0), right = Far (65535).
    let (dw, dh) = (60u32, 40u32);
    let mut bytes = Vec::with_capacity((dw * dh * 2) as usize);
    for _y in 0..dh {
        for x in 0..dw {
            let v = ((x as f32 / (dw - 1) as f32) * 65_535.0).round() as u16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    let bitmap = rawmakase_model::storage::bitmaps::Bitmap {
        width: dw,
        height: dh,
        channels: 1,
        depth: 2,
        data: bytes,
    };
    let hist = super::depth_histogram(&bitmap, 16);
    assert_eq!(hist.len(), 16);
    assert!(hist.iter().all(|&v| v > 0.5), "{hist:?}");
    let id = rawmakase_model::storage::mask_assets::register(bitmap).unwrap();
    let depth = crate::model::masks::BitmapMask {
        id,
        width: dw,
        height: dh,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: Some(crate::model::masks::BitmapSource {
            feature: crate::model::masks::FEATURE_DEPTH.into(),
            model: "test".into(),
            input: "test".into(),
        }),
    };
    let shape = MaskShape::DepthRange {
        low: 0.0,
        high: 0.3,
        falloff: [0.0, 0.2],
        depth: depth.clone(),
    };
    let w = weights(&im, group(vec![MaskComponent::new(shape)]), None);
    // Near (left edge) = 1.0, mid falloff (x ~ 0.4) ~ 0.5, Far (right edge) = 0.0.
    let at = |x: usize| w[20 * 60 + x];
    assert!(at(2) > 0.99, "near={}", at(2));
    assert!(at(24) > 0.2 && at(24) < 0.8, "mid={}", at(24));
    assert!(at(57) < 0.01, "far={}", at(57));

    // Missing depth map must fail rendering rather than silently drop the mask.
    let mut missing_depth = depth;
    missing_depth.id = format!("sha256:{}", "ab".repeat(32));
    let r = Recipe {
        masks: vec![group(vec![MaskComponent::new(MaskShape::DepthRange {
            low: 0.0,
            high: 0.5,
            falloff: [0.0, 0.1],
            depth: missing_depth,
        })])],
        ..Default::default()
    };
    let err = crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(err.to_string().contains("missing"), "{err}");
}

/// Beside a mask that renders, one that doesn't (hidden, or at no Amount) needs
/// neither its raster nor its depth map; shown again, it does.
#[test]
fn an_inactive_mask_without_its_raster_leaves_the_others_rendering() {
    let im = image(60, 40);
    let gone = crate::model::masks::BitmapMask {
        id: format!("sha256:{}", "cd".repeat(32)),
        width: 2,
        height: 2,
        sampling: crate::model::masks::BITMAP_SAMPLING,
        source: None,
    };
    let linear = MaskShape::Linear {
        from: [0., 0.5],
        to: [1., 0.5],
    };
    for shape in [
        MaskShape::Bitmap(gone.clone()),
        MaskShape::DepthRange {
            low: 0.,
            high: 0.5,
            falloff: [0., 0.1],
            depth: gone,
        },
    ] {
        let mut r = Recipe {
            masks: vec![
                group(vec![MaskComponent::new(linear.clone())]),
                group(vec![MaskComponent::new(shape)]),
            ],
            ..Default::default()
        };
        let render =
            |r: &Recipe| crate::develop::render(&im, &r.checked().unwrap(), 60, Cancel::NEVER);
        let only_linear = Recipe {
            masks: r.masks[..1].to_vec(),
            ..Default::default()
        };
        let expected = render(&only_linear).unwrap().pixels;
        r.masks[1].hidden = true;
        assert_eq!(render(&r).unwrap().pixels, expected);
        r.masks[1].hidden = false;
        r.masks[1].amount = 0.;
        assert_eq!(render(&r).unwrap().pixels, expected);
        r.masks[1].amount = 1.;
        assert!(render(&r).err().unwrap().to_string().contains("missing"));
    }
}

#[test]
fn the_selection_input_keeps_switched_off_spots_off() {
    use crate::model::panels::{Panel, PanelState};
    let mut user = Recipe::default();
    user.panels.set(Panel::SpotRemoval, PanelState::Off);
    let input = selection_input_recipe(&user);
    assert_eq!(input.panels.state(Panel::SpotRemoval), PanelState::Off);
    assert_eq!(
        input.panels.state(Panel::RedEye),
        user.panels.state(Panel::RedEye)
    );
}

/// Saved masks record these texts: a change to how they are made
/// makes every raster saved before it look made from another input.
#[test]
fn a_selections_input_is_known_by_the_texts_saved_masks_record() {
    assert_eq!(
        super::selection_image_key(2, 1, &[1, 2, 3, 4, 5, 6]),
        "3baabbb886c3e450a7e92a45f5b07c09"
    );
    assert_eq!(
        super::selection_input_identity("k", "v1", "blob", super::SelectionAsked::Auto),
        "110ee2145f5b7f57"
    );
    use super::{PromptClick, SelectionAsked, selection_input_text};
    assert_eq!(selection_input_text(SelectionAsked::Auto), "auto");
    let clicks = [
        PromptClick {
            x: 0.25,
            y: 0.75,
            positive: true,
        },
        PromptClick {
            x: 0.5,
            y: 0.125,
            positive: false,
        },
    ];
    let prompt = selection_input_text(SelectionAsked::Prompt {
        clicks: &clicks,
        bounds: Some([0.1, 0.2, 0.3, 0.4]),
    });
    assert_eq!(
        prompt,
        "prompt|0.2500,0.7500,true|0.5000,0.1250,false|[0.1000, 0.2000, 0.3000, 0.4000]"
    );
    // As the desktop's rasters record it, from before the text had an owner.
    assert_eq!(
        super::selection_input_identity(
            "k",
            "v1",
            "blob",
            SelectionAsked::Prompt {
                clicks: &clicks,
                bounds: Some([0.1, 0.2, 0.3, 0.4]),
            }
        ),
        "49e4bdcb46b415bb"
    );
    assert_eq!(
        selection_input_text(SelectionAsked::Prompt {
            clicks: &clicks[..1],
            bounds: None,
        }),
        "prompt|0.2500,0.7500,true"
    );
    assert_eq!(
        selection_input_text(SelectionAsked::Prompt {
            clicks: &[],
            bounds: Some([0., 0., 1., 1.]),
        }),
        "prompt|[0.0000, 0.0000, 1.0000, 1.0000]"
    );
    // Each value is rounded to four places, not cut.
    assert_eq!(
        selection_input_text(SelectionAsked::Prompt {
            clicks: &[PromptClick {
                x: 0.12345,
                y: 0.99996,
                positive: true,
            }],
            bounds: Some([-0., 0.00006, 0.99995, 1.]),
        }),
        "prompt|0.1235,1.0000,true|[-0.0000, 0.0001, 0.9999, 1.0000]"
    );
    assert_eq!(
        selection_input_text(SelectionAsked::Prompt {
            clicks: &[],
            bounds: None,
        }),
        "prompt"
    );
    // The image a selection model is given is this long on its long edge.
    assert_eq!(super::SELECTION_INPUT_EDGE, 1280);
}

#[test]
fn selection_crop_rect_pads_small_boxes_and_skips_large_ones() {
    // Coat button (~1.2% x 1.8% = 72x72 px on 6000x4000): padded to at least 512x512
    // native px so SAM 2 gets high decoder resolution while keeping surrounding coat context.
    let button = [0.494, 0.491, 0.506, 0.509];
    let rect = selection_crop_rect(6000, 4000, button).expect("small button crops");
    assert!(rect[0] < button[0] && rect[2] > button[2]);
    assert!(rect[1] < button[1] && rect[3] > button[3]);
    let cw = (rect[2] - rect[0]) * 6000.0;
    let ch = (rect[3] - rect[1]) * 4000.0;
    assert!((cw - 512.0).abs() < 1.0, "expected ~512 px wide, got {cw}");
    assert!((ch - 512.0).abs() < 1.0, "expected ~512 px tall, got {ch}");

    // Lips (6% x 3% = 360x120 px on 6000x4000): 6x long side = 2160x2160 px
    // so SAM 2 sees the whole face around the lips.
    let lips = [0.47, 0.485, 0.53, 0.515];
    let rect = selection_crop_rect(6000, 4000, lips).expect("lips crop");
    let cw = (rect[2] - rect[0]) * 6000.0;
    let ch = (rect[3] - rect[1]) * 4000.0;
    assert!(
        (cw - 2160.0).abs() < 2.0,
        "expected ~2160 px wide, got {cw}"
    );
    assert!(
        (ch - 2160.0).abs() < 2.0,
        "expected ~2160 px tall, got {ch}"
    );

    // Corner box shifts inside [0, 1]² without shrinking the context window.
    let corner = [0.001, 0.001, 0.011, 0.016];
    let rect = selection_crop_rect(6000, 4000, corner).expect("corner box crops");
    assert_eq!(rect[0], 0.0);
    assert_eq!(rect[1], 0.0);
    assert!(rect[2] > corner[2] && rect[3] > corner[3]);
    assert!(((rect[2] - rect[0]) * 6000.0 - 512.0).abs() < 1.0);

    // Large object (40% x 50%): stays on the full-photo fast path.
    assert_eq!(
        selection_crop_rect(6000, 4000, [0.3, 0.25, 0.7, 0.75]),
        None
    );

    // Small photo where MIN_CROP_SIDE exceeds half the area: never crops.
    assert_eq!(selection_crop_rect(640, 480, [0.45, 0.45, 0.5, 0.5]), None);
}

#[test]
fn selection_focus_viewport_crops_when_zoomed_in_and_skips_fit() {
    // Zoomed in to a 20% x 25% region (1200x1000 px on 6000x4000): used directly.
    let view = [0.40, 0.30, 0.60, 0.55];
    let rect = selection_focus_crop_rect(6000, 4000, SelectionFocus::Viewport(view))
        .expect("zoomed-in viewport crops");
    assert!((rect[0] - view[0]).abs() < 1e-5);
    assert!((rect[1] - view[1]).abs() < 1e-5);
    assert!((rect[2] - view[2]).abs() < 1e-5);
    assert!((rect[3] - view[3]).abs() < 1e-5);

    // Very tight zoom (240x160 px): expanded to MIN_CROP_SIDE (512x512 px) so the
    // model keeps surrounding context.
    let tight = [0.48, 0.48, 0.52, 0.52];
    let rect = selection_focus_crop_rect(6000, 4000, SelectionFocus::Viewport(tight))
        .expect("tight viewport crops");
    let cw = (rect[2] - rect[0]) * 6000.0;
    let ch = (rect[3] - rect[1]) * 4000.0;
    assert!((cw - 512.0).abs() < 1.0, "got {cw}");
    assert!((ch - 512.0).abs() < 1.0, "got {ch}");

    // Zoomed out (Fit, or > 50% of area): stays on the full photo.
    assert_eq!(
        selection_focus_crop_rect(6000, 4000, SelectionFocus::Viewport([0.0, 0.0, 1.0, 1.0])),
        None
    );
    assert_eq!(
        selection_focus_crop_rect(6000, 4000, SelectionFocus::Viewport([0.1, 0.1, 0.9, 0.9])),
        None
    );
}

#[test]
fn selection_input_region_renders_small_box_at_native_detail_and_pastes_back() {
    let mut im = image(2400, 1800);
    // Paint a bright button at [0.50..0.52, 0.40..0.42] = pixels [1200..1248, 720..756].
    for y in 720..756 {
        for x in 1200..1248 {
            im.pixels[(y * 2400 + x) as usize] = [0.9, 0.9, 0.9];
        }
    }
    let bounds = [0.50, 0.40, 0.52, 0.42];
    let (rendered, crop) = selection_input_region(
        &im,
        &Recipe::default(),
        SelectionFocus::Box(bounds),
        Cancel::NEVER,
    )
    .unwrap();
    let crop = crop.expect("small box on 2400x1800 should crop");
    assert_eq!((crop.full_width, crop.full_height), (2400, 1800));
    assert!(crop.rect[0] < bounds[0] && crop.rect[2] > bounds[2]);
    assert!(crop.rect[1] < bounds[1] && crop.rect[3] > bounds[3]);
    // Native 512x512 crop (not downscaled by 2400 -> 1280).
    assert!(rendered.width >= 512 && rendered.width <= 516);
    assert!(rendered.height >= 512 && rendered.height <= 516);

    // Verify the bright button actually sits at the remapped centre in the crop's RGB.
    let [x0, y0, x1, y1] = crop.rect;
    let rgb = rendered.rgb8();
    let bx = (((0.51 - x0) / (x1 - x0)) * rendered.width as f32) as usize;
    let by = (((0.41 - y0) / (y1 - y0)) * rendered.height as f32) as usize;
    let center_r = rgb[(by * rendered.width as usize + bx) * 3];
    let corner_r = rgb[0];
    assert!(
        center_r > corner_r.saturating_add(40),
        "bright button should appear at remapped centre ({center_r} vs corner {corner_r})"
    );

    // Stamp a solid coverage covering the remapped button back into full frame.
    let mut cov = vec![0u8; (rendered.width * rendered.height) as usize];
    for cy in 0..rendered.height {
        let v = y0 + (cy as f32 + 0.5) / rendered.height as f32 * (y1 - y0);
        for cx in 0..rendered.width {
            let u = x0 + (cx as f32 + 0.5) / rendered.width as f32 * (x1 - x0);
            if (bounds[0]..=bounds[2]).contains(&u) && (bounds[1]..=bounds[3]).contains(&v) {
                cov[(cy * rendered.width + cx) as usize] = 255;
            }
        }
    }
    let (out_w, out_h, pasted) =
        paste_cropped_coverage(rendered.width, rendered.height, &cov, crop, 4096);
    assert_eq!((out_w, out_h), (2400, 1800));
    // Centre of the button is selected; corners of the photo are zero.
    assert_eq!(pasted[(738 * out_w + 1224) as usize], 255);
    assert_eq!(pasted[0], 0);
    assert_eq!(pasted[(out_w * out_h - 1) as usize], 0);

    // Large box stays uncropped.
    let (_, none) = selection_input_region(
        &im,
        &Recipe::default(),
        SelectionFocus::Box([0.1, 0.1, 0.8, 0.8]),
        Cancel::NEVER,
    )
    .unwrap();
    assert!(none.is_none());
}

#[test]
fn selection_input_region_matches_oriented_portrait_coordinates() {
    // 2400x1800 sensor rotated 90° CW (LibRaw flip 6) -> 1800x2400 portrait.
    let mut im = image(2400, 1800);
    im.metadata.flip = 6;
    // Paint a bright marker at oriented portrait coords u=0.30, v=0.25.
    // Under orientation 6 (90° CW): oriented (u, v) samples sensor (v, 1 - u).
    let sx_center = (0.25 * 2400.0) as u32;
    let sy_center = ((1.0 - 0.30) * 1800.0) as u32;
    for y in (sy_center - 20)..(sy_center + 20) {
        for x in (sx_center - 20)..(sx_center + 20) {
            im.pixels[(y * 2400 + x) as usize] = [0.95, 0.95, 0.95];
        }
    }
    let bounds = [0.29, 0.24, 0.31, 0.26];
    let (rendered, crop) = selection_input_region(
        &im,
        &Recipe::default(),
        SelectionFocus::Box(bounds),
        Cancel::NEVER,
    )
    .unwrap();
    let crop = crop.expect("portrait small box should crop");
    assert_eq!((crop.full_width, crop.full_height), (1800, 2400));
    let [x0, y0, x1, y1] = crop.rect;
    let rgb = rendered.rgb8();
    let bx = (((0.30 - x0) / (x1 - x0)) * rendered.width as f32) as usize;
    let by = (((0.25 - y0) / (y1 - y0)) * rendered.height as f32) as usize;
    let marker_r = rgb[(by * rendered.width as usize + bx) * 3];
    let corner_r = rgb[0];
    assert!(
        marker_r > corner_r.saturating_add(60),
        "marker on EXIF-rotated portrait should sit at remapped centre ({marker_r} vs {corner_r})"
    );
}

#[test]
fn resample_coverage_preserves_spatial_position_across_resolutions() {
    // 100x80 raster with a bright patch at the centre [40..60, 30..50].
    let mut src = vec![0u8; 100 * 80];
    for y in 30..50 {
        for x in 40..60 {
            src[y * 100 + x] = 255;
        }
    }
    let dst = resample_coverage(100, 80, &src, 200, 160);
    assert_eq!(dst.len(), 200 * 160);
    assert_eq!(dst[80 * 200 + 100], 255);
    assert_eq!(dst[0], 0);
    assert_eq!(dst[159 * 200 + 199], 0);
}

#[test]
fn paste_cropped_coverage_handles_small_or_zero_max_side_without_panicking() {
    let crop = SelectionCrop {
        rect: [0.25, 0.25, 0.75, 0.75],
        full_width: 2400,
        full_height: 1800,
    };
    let cov = vec![255u8; 64 * 48];
    for max_side in [0, 1, 128] {
        let (w, h, out) = paste_cropped_coverage(64, 48, &cov, crop, max_side);
        assert!(w >= 1 && h >= 1);
        assert_eq!(out.len(), (w * h) as usize);
        if max_side > 0 {
            assert!(w <= max_side && h <= max_side);
        }
    }
}

#[test]
fn mask_color_grading_full_frame_matches_global_for_all_regions_and_bw() {
    use crate::model::color_grading::ColorGrading;
    let im = image(64, 48);
    let mut base = Recipe::with_profiles(&im.metadata, &[]);
    base.sharpening = 0.;
    let full_mask = |grading: ColorGrading| MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, -1.],
            to: [0.5, -2.],
        })],
        adjust: LocalAdjust {
            grading,
            ..Default::default()
        },
        ..Default::default()
    };
    let grading = ColorGrading {
        shadows: [210. / 360., 0.45, -0.2],
        midtones: [35. / 360., 0.3, 0.1],
        highlights: [50. / 360., 0.4, 0.15],
        global: [300. / 360., 0.2, -0.1],
        blending: 0.72,
        balance: -0.28,
    };
    for monochrome in [false, true] {
        let mut global = base.clone();
        global.effects.monochrome = monochrome;
        global.grading = [grading.shadows, grading.midtones, grading.highlights];
        global.effects.global_grade = grading.global;
        global.effects.blending = grading.blending;
        global.effects.balance = grading.balance;

        let mut masked = base.clone();
        masked.effects.monochrome = monochrome;
        masked.masks.push(full_mask(grading));

        let g_out =
            crate::develop::render(&im, &global.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let m_out =
            crate::develop::render(&im, &masked.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max = g_out
            .pixels
            .iter()
            .flatten()
            .zip(m_out.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            max < 1e-5,
            "monochrome={monochrome}: full-frame mask grading drifted from global (max={max})"
        );
    }
}

#[test]
fn mask_color_grading_amount_extrapolates_and_clamps_before_weight() {
    use crate::develop::color_grade_curves::ChannelCurves;
    use crate::model::color_grading::ColorGrading;
    let grading = ColorGrading {
        shadows: [210. / 360., 1.0, -0.8],
        highlights: [45. / 360., 0.8, -0.5],
        blending: 0.5,
        balance: 0.,
        ..Default::default()
    };
    // Amount = 0 produces no curve.
    assert!(ChannelCurves::for_local(&grading, 0.).is_none());
    // Neutral grading (even with non-default dormant values) produces no curve.
    assert!(
        ChannelCurves::for_local(
            &ColorGrading {
                shadows: [0.5, 0., 0.],
                blending: 0.9,
                balance: -0.5,
                ..Default::default()
            },
            1.
        )
        .is_none()
    );

    let c1 = ChannelCurves::for_local(&grading, 1.).unwrap();
    let c_half = ChannelCurves::for_local(&grading, 0.5).unwrap();
    let c2 = ChannelCurves::for_local(&grading, 2.).unwrap();
    let mut saw_clamped = false;
    for k in 0..c1.gain.len() {
        for ch in 0..3 {
            let g1 = c1.gain[k][ch];
            assert!((c_half.gain[k][ch] - (1. + 0.5 * (g1 - 1.))).abs() < 1e-6);
            let raw2 = 1. + 2. * (g1 - 1.);
            if raw2 < 0. {
                saw_clamped = true;
                assert_eq!(c2.gain[k][ch], 0.);
            } else {
                assert!((c2.gain[k][ch] - raw2).abs() < 1e-6);
            }
        }
    }
    assert!(
        saw_clamped,
        "expected at least one gain < 0.5 to clamp at Amount=2"
    );

    // Verify weight w = 128/255 blends with the already-clamped Amount=2 gain.
    let weights = MaskWeights::with_groups(
        vec![[0.; crate::develop::masks::local::LEN]],
        vec![[0.; 4]],
        vec![Some(c2.clone())],
        vec![None],
        vec![None],
        vec![0],
        Arc::new(vec![128]),
    );
    let rgb = [0.05, 0.05, 0.05];
    let got = weights.apply_curves_and_grades(0, rgb);
    let pro_in = crate::color::mul(crate::camera_profiles::RGB_TO_PRO, rgb);
    let w = 128. / 255.;
    let pro_expected: [f32; 3] =
        std::array::from_fn(|c| pro_in[c] + w * (c2.channel(c, pro_in[c]) - pro_in[c]));
    let expected = crate::color::mul(crate::camera_profiles::PRO_TO_RGB, pro_expected);
    for c in 0..3 {
        assert!(
            (got[c] - expected[c]).abs() < 1e-6,
            "{got:?} vs {expected:?}"
        );
    }
}

#[test]
fn mask_color_grading_order_local_sat_bw_and_panel_switches() {
    use crate::model::color_grading::ColorGrading;
    use crate::model::panels::{Panel, PanelState};
    let im = image(48, 32);
    let mut base = Recipe::with_profiles(&im.metadata, &[]);
    base.sharpening = 0.;
    let full = |adjust: LocalAdjust| MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, -1.],
            to: [0.5, -2.],
        })],
        adjust,
        ..Default::default()
    };
    let grade_a = ColorGrading {
        shadows: [210. / 360., 0.8, -0.5],
        highlights: [30. / 360., 0.5, 0.4],
        ..Default::default()
    };
    let grade_b = ColorGrading {
        shadows: [40. / 360., 0.7, 0.6],
        midtones: [150. / 360., 0.6, -0.3],
        ..Default::default()
    };
    // 1. Multi-mask composition is sequential and non-commutative.
    let mut ab = base.clone();
    ab.masks = vec![
        full(LocalAdjust {
            grading: grade_a,
            ..Default::default()
        }),
        full(LocalAdjust {
            grading: grade_b,
            ..Default::default()
        }),
    ];
    let mut ba = base.clone();
    ba.masks = vec![ab.masks[1].clone(), ab.masks[0].clone()];
    let out_ab = crate::develop::render(&im, &ab.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let out_ba = crate::develop::render(&im, &ba.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let order_diff = out_ab
        .pixels
        .iter()
        .flatten()
        .zip(out_ba.pixels.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        order_diff > 0.01,
        "mask Color Grading must apply sequentially in mask order (diff={order_diff})"
    );

    // 2. LocalSaturation = -100 runs BEFORE Mask Color Grading (tints desaturated pixels).
    let mut sat_and_grade = base.clone();
    sat_and_grade.masks = vec![full(LocalAdjust {
        saturation: -1.,
        grading: ColorGrading {
            midtones: [210. / 360., 0.8, 0.],
            ..Default::default()
        },
        ..Default::default()
    })];
    let out_sat =
        crate::develop::render(&im, &sat_and_grade.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let chroma = out_sat
        .pixels
        .iter()
        .map(|p| (p[2] - p[0]).abs())
        .fold(0f32, f32::max);
    assert!(
        chroma > 0.05,
        "Mask Color Grading must tint pixels after LocalSaturation=-100 (max B-R={chroma})"
    );

    // 3. Panel::ColorGrading Off leaves Mask Color Grading ON; Panel::Masks Off turns it OFF.
    let mut with_grade = base.clone();
    with_grade.masks = vec![full(LocalAdjust {
        grading: grade_a,
        ..Default::default()
    })];
    let mut split_off = with_grade.clone();
    split_off.panels.set(Panel::ColorGrading, PanelState::Off);
    let mut masks_off = with_grade.clone();
    masks_off.panels.set(Panel::Masks, PanelState::Off);

    let r_plain = crate::develop::render(&im, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let r_on =
        crate::develop::render(&im, &with_grade.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let r_split_off =
        crate::develop::render(&im, &split_off.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let r_masks_off =
        crate::develop::render(&im, &masks_off.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_eq!(r_on.pixels, r_split_off.pixels);
    assert_eq!(r_plain.pixels, r_masks_off.pixels);
    assert_ne!(r_on.pixels, r_plain.pixels);

    // 4. Black & White without global grading is still tinted by Mask Color Grading.
    let mut bw = base;
    bw.effects.monochrome = true;
    let bw_plain = crate::develop::render(&im, &bw.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    bw.masks = vec![full(LocalAdjust {
        grading: ColorGrading {
            midtones: [40. / 360., 0.8, 0.],
            ..Default::default()
        },
        ..Default::default()
    })];
    let bw_graded = crate::develop::render(&im, &bw.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let bw_tint = bw_graded
        .pixels
        .iter()
        .map(|p| (p[0] - p[2]).abs())
        .fold(0f32, f32::max);
    assert!(
        bw_tint > 0.05,
        "B&W mask grading must tint gray ({bw_tint})"
    );
    assert_ne!(bw_plain.pixels, bw_graded.pixels);
}

#[test]
fn stage_cache_reuses_mask_weights_on_color_grading_edits() {
    use crate::model::color_grading::ColorGrading;
    let im = Arc::new(image(64, 48));
    let mut r = Recipe::with_profiles(&im.metadata, &[]);
    r.sharpening = 0.;
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 0.5],
            to: [1., 0.5],
        })],
        adjust: LocalAdjust {
            grading: ColorGrading {
                shadows: [210. / 360., 0.5, 0.],
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    });
    let toned = crate::develop::pipeline::Toned {
        image: im.clone(),
        untextured: None,
        scale: 1.,
        measured: None,
        unretouched: None,
        signed_measured: None,
        measures: None,
        measure_crop: None,
        ca_applied: false,
    };
    let filters = crate::develop::filters::ResolvedFilters::none();
    let g = Geometry::new(&im, &r, 0);
    let region = [0, 0, g.width, g.height];
    let mut cache = crate::develop::stage_cache::StageCache::default();
    let mut retouch = crate::develop::retouch::RetouchCache::default();
    let mut backend = crate::develop::preview_renderer::Backend::default();
    let mut notices = Vec::new();
    let mut stages = crate::develop::preview_renderer::Stages {
        cache: &mut cache,
        retouch: &mut retouch,
        backend: &mut backend,
        display: None,
        hdr: None,
        hdr_marks: None,
        measure_crop: None,
        threshold: None,
        judging: false,
        judge_only: false,
        histogram: false,
        filters: &filters,
        filter_notices: &mut notices,
    };
    let w1 = crate::develop::pipeline::mask_weights(
        &toned,
        &r,
        &filters,
        &g,
        region,
        0.,
        None,
        Some(&mut stages),
        Cancel::NEVER,
    )
    .unwrap()
    .unwrap();
    let p1 = w1.packed();
    assert!(w1.has_grades());

    // Editing the mask's Color Grading must reuse the cached weight and packed buffers.
    r.masks[0].adjust.grading.shadows = [40. / 360., 0.8, 0.2];
    let w2 = crate::develop::pipeline::mask_weights(
        &toned,
        &r,
        &filters,
        &g,
        region,
        0.,
        None,
        Some(&mut stages),
        Cancel::NEVER,
    )
    .unwrap()
    .unwrap();
    let p2 = w2.packed();
    assert!(Arc::ptr_eq(&w1.data, &w2.data));
    assert!(Arc::ptr_eq(&p1, &p2));
    assert_ne!(w1.grades, w2.grades);
}

/// In Color mode, a look's RGBTable runs before Local Hue/Saturation (so
/// `LocalSaturation = -1.0` desaturates the post-LUT colors), and Mask Color
/// Grading runs after Local Hue/Saturation (tinting the desaturated gray).
#[test]
fn mask_color_grading_order_with_look_rgb_table_and_local_saturation() {
    let mut im = image(48, 32);
    im.metadata.make = "Test".into();
    im.metadata.model = "Camera".into();
    im.metadata.cam_xyz = [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]];
    let profile = crate::camera_profiles::CameraProfile::creative_for_test(&im.metadata)
        .with_test_rgb_tables()
        .remove(0);

    // Confirm the test RGBTable actually tints pixels on its own.
    let mut base = Recipe {
        profile: Some(Arc::new(profile)),
        sharpening: 0.,
        ..Recipe::with_profiles(&im.metadata, &[])
    };
    let with_lut = crate::develop::render(&im, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let mid = with_lut.pixels[with_lut.pixels.len() / 2];
    let lut_spread =
        mid.iter().fold(0f32, |a, v| a.max(*v)) - mid.iter().fold(1f32, |a, v| a.min(*v));
    assert!(lut_spread > 0.01, "expected test RGBTable to tint pixels");

    // Full-frame mask with LocalSaturation = -1.0 must desaturate the post-LUT
    // colors to neutral gray.
    base.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, -1.],
            to: [0.5, -2.],
        })],
        adjust: LocalAdjust {
            saturation: -1.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let desat = crate::develop::render(&im, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let desat_mid = desat.pixels[desat.pixels.len() / 2];
    let desat_spread = desat_mid.iter().fold(0f32, |a, v| a.max(*v))
        - desat_mid.iter().fold(1f32, |a, v| a.min(*v));
    assert!(
        desat_spread < 1e-4,
        "LocalSaturation=-1.0 must run after Look RGBTable (spread={desat_spread}, rgb={desat_mid:?})"
    );

    // Adding Mask Color Grading on the same mask tints the desaturated gray.
    base.masks[0].adjust.grading.midtones = [210. / 360., 0.7, 0.];
    let tinted = crate::develop::render(&im, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let tinted_mid = tinted.pixels[tinted.pixels.len() / 2];
    assert!(
        tinted_mid[2] > tinted_mid[0] + 0.05,
        "Mask Color Grading must run after LocalSaturation (rgb={tinted_mid:?})"
    );
}

/// Camera Raw 19.0.1's Mask Blacks: exact slope symmetry `k(-s) = 1 / k(+s)` across
/// `-2..=+2`, smooth continuation beyond `|s| = 2`, fixed point at white (`1.0`),
/// HDR `sqrt(x + 1/256)` curve values, additive overlapping masks, `Amount` scaling,
/// and color-stage ordering (after profile tone curve / B&W, before Color Grading).
#[test]
fn mask_blacks_slope_sdr_hdr_order_amount_and_overlap() {
    use crate::develop::masks::local::{blacks_hdr, blacks_sdr, blacks_slope};

    assert_eq!(blacks_slope(0.), 1.);
    // Measured Camera Raw 19.0.1 slopes across s = -2..=+2.
    for (s, want) in [
        (-2.0f32, 1.7021),
        (-1.5, 1.5514),
        (-1.0, 1.3793),
        (-0.5, 1.1917),
        (0.5, 0.8392),
        (1.0, 0.7250),
        (1.5, 0.6446),
        (2.0, 0.5875),
    ] {
        let got = blacks_slope(s);
        assert!(
            (got - want).abs() < 5e-4,
            "blacks_slope({s}) = {got}, expected {want}"
        );
        let recip = blacks_slope(-s);
        assert!(
            (got * recip - 1.).abs() < 1e-5,
            "expected k({s}) * k({}) == 1, got {}",
            -s,
            got * recip
        );
    }
    // Smooth positive continuation past |s| = 2 under heavy overlapping masks.
    assert!(blacks_slope(4.0) > 0.15 && blacks_slope(4.0) < blacks_slope(2.0));
    assert!(blacks_slope(-4.0) > blacks_slope(-2.0) && blacks_slope(-4.0).is_finite());

    // HDR curve fixes white, crushes shadows and brightens above white for s < 0,
    // and lifts shadows and pulls down above white for s > 0 (matching Camera Raw 19.0.1
    // linear-ramp measurements at s = ±0.5).
    for s in [-1.0f32, -0.5, 0.5, 1.0] {
        let w = blacks_hdr(s, [1.; 3]);
        assert!(
            w.iter().all(|v| (*v - 1.).abs() < 1e-5),
            "white must stay fixed at s={s}: {w:?}"
        );
    }
    let neg_shadow = blacks_hdr(-0.5, [0.1317; 3])[0];
    let neg_hi = blacks_hdr(-0.5, [5.4434; 3])[0];
    assert!(
        (neg_shadow - 0.0570).abs() < 1e-3,
        "HDR Blacks -50 at 0.1317: {neg_shadow}"
    );
    assert!(
        (neg_hi - 6.7011).abs() < 5e-3,
        "HDR Blacks -50 at 5.4434: {neg_hi}"
    );
    let pos_shadow = blacks_hdr(0.5, [0.0022; 3])[0];
    let pos_hi = blacks_hdr(0.5, [5.4434; 3])[0];
    assert!(
        (pos_shadow - 0.0475).abs() < 1e-3,
        "HDR Blacks +50 at 0.0022: {pos_shadow}"
    );
    assert!(
        (pos_hi - 4.4897).abs() < 5e-3,
        "HDR Blacks +50 at 5.4434: {pos_hi}"
    );

    // SDR curve fixes white, darkens midtones for s < 0 and lifts shadows for s > 0.
    let sdr_w = blacks_sdr(-0.5, [1.; 3]);
    assert!(sdr_w.iter().all(|v| (*v - 1.).abs() < 1e-5), "{sdr_w:?}");
    let sdr_neg = blacks_sdr(-0.5, [0.2; 3]);
    let sdr_pos = blacks_sdr(0.5, [0.02; 3]);
    assert!(
        sdr_neg[1] < 0.15,
        "SDR Blacks -50 should darken: {sdr_neg:?}"
    );
    assert!(sdr_pos[1] > 0.04, "SDR Blacks +50 should lift: {sdr_pos:?}");

    // Pipeline behavior: overlapping -0.5 + -0.5 matches single -1.0, and -0.5 at
    // Amount 1.5 matches -0.75 at Amount 1.0 (in both Color and B&W).
    let im = image(24, 16);
    let mut base = Recipe::with_profiles(&im.metadata, &[]);
    base.sharpening = 0.;
    let full_blacks = |blacks: f32, amount: f32| MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, -1.],
            to: [0.5, -2.],
        })],
        amount,
        adjust: LocalAdjust {
            blacks,
            ..Default::default()
        },
        ..Default::default()
    };
    for monochrome in [false, true] {
        let mut two = base.clone();
        two.effects.monochrome = monochrome;
        two.masks = vec![full_blacks(-0.5, 1.), full_blacks(-0.5, 1.)];
        let mut one = base.clone();
        one.effects.monochrome = monochrome;
        one.masks = vec![full_blacks(-1.0, 1.)];
        let out_two =
            crate::develop::render(&im, &two.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let out_one =
            crate::develop::render(&im, &one.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let diff = out_two
            .pixels
            .iter()
            .flatten()
            .zip(out_one.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            diff < 1e-5,
            "monochrome={monochrome}: two -0.5 masks must match one -1.0 mask (diff={diff})"
        );
    }
    let mut scaled = base.clone();
    scaled.masks = vec![full_blacks(-0.5, 1.5)];
    let mut direct = base;
    direct.masks = vec![full_blacks(-0.75, 1.0)];
    let out_scaled =
        crate::develop::render(&im, &scaled.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let out_direct =
        crate::develop::render(&im, &direct.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let diff = out_scaled
        .pixels
        .iter()
        .flatten()
        .zip(out_direct.pixels.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        diff < 1e-5,
        "Amount 1.5 * -0.5 must match -0.75 (diff={diff})"
    );

    // Stage-order verification in both SDR and HDR Color mode:
    // LocalSaturation -> Mask Blacks -> Global Color Grading.
    // On a chromatic image, full desaturation (-1.0) followed by Mask Blacks (-0.5)
    // and blue global Color Grading must still leave the blue grading tint intact
    // (proving LocalSaturation ran before global Color Grading, and Mask Blacks ran
    // before global Color Grading without erasing its tint).
    let mut chrom = image(16, 16);
    chrom.pixels = vec![[0.6, 0.3, 0.05]; 16 * 16].into();
    let mut sdr_ord = Recipe::with_profiles(&chrom.metadata, &[]);
    sdr_ord.sharpening = 0.;
    sdr_ord.grading[1] = [210. / 360., 0.8, 0.];
    sdr_ord.masks = vec![MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, -1.],
            to: [0.5, -2.],
        })],
        adjust: LocalAdjust {
            saturation: -1.0,
            blacks: -0.5,
            ..Default::default()
        },
        ..Default::default()
    }];
    let out_sdr_ord =
        crate::develop::render(&chrom, &sdr_ord.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let px_sdr = out_sdr_ord.pixels[out_sdr_ord.pixels.len() / 2];
    assert!(
        px_sdr[2] > px_sdr[0] + 0.05,
        "SDR Color: global Color Grading must run after LocalSaturation and Mask Blacks ({px_sdr:?})"
    );

    // Same ordering check in HDR Color mode via `render_hdr`, plus direct check that
    // `LocalSaturation = -1.0` runs before `blacks_hdr` (so the desaturated gray
    // receives `blacks_hdr` uniformly rather than per-channel before desaturation).
    let profile = std::sync::Arc::new(crate::camera_profiles::CameraProfile::embedded(
        &chrom.metadata,
    ));
    let mut hdr_ord = sdr_ord;
    hdr_ord.profile = Some(profile);
    hdr_ord.hdr.enabled = true;
    let out_hdr_ord = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_ord.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap();
    let px_hdr = out_hdr_ord.pixels[out_hdr_ord.pixels.len() / 2];
    assert!(
        px_hdr[2] > px_hdr[0] + 0.05,
        "HDR Color: global Color Grading must run after LocalSaturation and Mask Blacks ({px_hdr:?})"
    );

    // Without global grading, HDR Color with LocalSaturation=-1.0 + LocalBlacks=-0.5
    // must match `blacks_hdr(-0.5, sat_only)` (since LocalSaturation runs before
    // ProfileToneCurve and Mask Blacks runs after it) rather than the reversed order.
    let mut hdr_base = hdr_ord.clone();
    hdr_base.grading = [[0.; 3]; 3];
    hdr_base.masks.clear();
    let base_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_base.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let mut hdr_sat_only = hdr_base.clone();
    hdr_sat_only.masks = hdr_ord.masks.clone();
    hdr_sat_only.masks[0].adjust.blacks = 0.;
    let sat_only_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_sat_only.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let mut hdr_sat_bla = hdr_base.clone();
    hdr_sat_bla.masks = hdr_ord.masks.clone();
    let got_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_sat_bla.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let mut d_sat = [0f32; crate::develop::masks::local::LEN];
    d_sat[crate::develop::masks::local::slot::SATURATION] = -1.0;
    let sat_then_bla = blacks_hdr(-0.5, sat_only_px);
    let bla_then_sat =
        crate::develop::masks::local::desaturate_hdr(&d_sat, blacks_hdr(-0.5, base_px));
    assert!(
        (got_px[1] - sat_then_bla[1]).abs() < 1e-4,
        "HDR Color must apply LocalSaturation before Mask Blacks: got {got_px:?}, sat->bla {sat_then_bla:?}, bla->sat {bla_then_sat:?}"
    );
    assert!(
        (sat_then_bla[1] - bla_then_sat[1]).abs() > 0.01,
        "test input must separate the two orders"
    );

    // Exercise `HdrFinish::finish`'s general (`else`) path quantitatively:
    // 1. Color mode with global Color Grading must apply `local_blacks` before `grade`,
    //    differing from both omitting `local_blacks` and reversing to `grade -> blacks`.
    let mut hdr_grade_only = hdr_ord.clone();
    hdr_grade_only.masks[0].adjust.blacks = 0.;
    let grade_only_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_grade_only.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let grade = crate::develop::color_grade::ColorGrade::new(&hdr_ord).unwrap();
    let bla_then_grade = crate::color::mul(
        crate::camera_profiles::RGB_TO_PRO,
        grade.apply_hdr(crate::color::mul(
            crate::camera_profiles::PRO_TO_RGB,
            sat_then_bla,
        )),
    );
    let grade_then_bla = blacks_hdr(-0.5, grade_only_px);
    for c in 0..3 {
        assert!(
            (px_hdr[c] - bla_then_grade[c]).abs() < 1e-4,
            "HDR general Color path must apply Mask Blacks before global Color Grading (ch {c}): got {px_hdr:?}, expected {bla_then_grade:?}"
        );
    }
    assert!(
        (px_hdr[1] - grade_only_px[1]).abs() > 0.01,
        "HDR general Color path must not drop Mask Blacks: {px_hdr:?} vs {grade_only_px:?}"
    );
    assert!(
        (0..3).any(|c| (px_hdr[c] - grade_then_bla[c]).abs() > 0.01),
        "HDR general Color path must distinguish blacks->grade from grade->blacks: {px_hdr:?} vs {grade_then_bla:?}"
    );

    // 2. HDR B&W (`gray_grid.is_some()`) must apply Mask Blacks after gray conversion.
    let mut hdr_bw_base = hdr_base;
    hdr_bw_base.effects.monochrome = true;
    let bw_base_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_bw_base.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let mut hdr_bw_bla = hdr_bw_base;
    hdr_bw_bla.masks = hdr_ord.masks;
    hdr_bw_bla.masks[0].adjust.saturation = 0.;
    let bw_bla_px = crate::develop::quality::render_hdr(
        &chrom,
        &hdr_bw_bla.checked().unwrap(),
        None,
        0,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels[out_hdr_ord.pixels.len() / 2];
    let expected_bw_bla = blacks_hdr(-0.5, bw_base_px);
    for c in 0..3 {
        assert!(
            (bw_bla_px[c] - expected_bw_bla[c]).abs() < 1e-4,
            "HDR B&W must apply Mask Blacks after gray conversion (ch {c}): got {bw_bla_px:?}, expected {expected_bw_bla:?}"
        );
    }
    assert!(
        (bw_bla_px[1] - bw_base_px[1]).abs() > 0.02,
        "HDR B&W Mask Blacks must change output: {bw_bla_px:?} vs {bw_base_px:?}"
    );
}

/// A RAW photo of a few camera colors with a matrix-only profile, and its recipe at
/// `temperature` and `tint`.
fn lit_photo(temperature: f32, tint: f32) -> (CameraImage, Recipe) {
    let mut im = image(4, 2);
    im.metadata.wb = [2., 1., 1.5];
    im.metadata.cam_xyz = [
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.52],
    ];
    im.pixels = (0..8)
        .map(|i| {
            let t = i as f32 / 8.;
            [0.05 + 0.2 * t, 0.2 - 0.1 * t, 0.08 + 0.1 * (1. - t)]
        })
        .collect::<Vec<_>>()
        .into();
    let profile =
        crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap();
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        temperature,
        tint,
        ..Default::default()
    };
    r.update_wb(&im.metadata);
    (im, r)
}
/// `r` with a profile whose two HueSatMaps blend by the temperature.
fn with_hue_tables(mut r: Recipe) -> Recipe {
    let profile = r.profile.as_deref().cloned().expect("a profile");
    r.profile = Some(std::sync::Arc::new(profile.with_test_tables()));
    r
}
fn light(temperature: f32, tint: f32) -> LocalAdjust {
    LocalAdjust {
        white_balance: Some(crate::model::masks::MaskWhiteBalance { temperature, tint }),
        ..Default::default()
    }
}
/// `r` developed with `masks`, each an adjustment, its Amount and its weight (of 255)
/// over the whole photo.
fn develop_masked(im: &CameraImage, r: &Recipe, masks: &[(LocalAdjust, f32, u8)]) -> Vec<[f32; 3]> {
    use crate::develop::masks::local::LocalDeltas;
    let mut r = r.clone();
    r.masks = masks
        .iter()
        .map(|(adjust, amount, _)| MaskGroup {
            adjust: *adjust,
            amount: *amount,
            ..group(vec![])
        })
        .collect();
    let weights = MaskWeights::new(
        masks
            .iter()
            .map(|(a, amount, _)| a.delta(*amount))
            .collect(),
        std::sync::Arc::new(
            (0..im.pixels.len())
                .flat_map(|_| masks.iter().map(|m| m.2))
                .collect(),
        ),
    );
    let samples = crate::develop::pipeline::Samples {
        width: im.width,
        height: im.height,
        pixels: im.pixels.to_vec(),
        positions: (0..im.pixels.len())
            .map(|i| [(i % 4) as f32, (i / 4) as f32])
            .collect(),
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    crate::develop::pipeline::develop_samples(
        crate::develop::pipeline::Source::new(im),
        &r,
        &samples,
        rawmakase_cancel::Cancel::new(&stop),
        (!masks.is_empty()).then_some(&weights),
    )
    .unwrap()
    .pixels
}
fn furthest(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        // `f32::max` would pass over a NaN.
        .fold(0., |max, d| {
            if d.is_nan() {
                f32::INFINITY
            } else {
                max.max(d)
            }
        })
}
/// How far apart `a` and `b` are on average, which one channel of a color near the gamut's
/// edge does not decide as it does [`furthest`].
fn apart(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
    let sum: f32 = a
        .iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .sum();
    sum / (3 * a.len()) as f32
}
#[test]
fn a_mask_light_renders_as_the_photo_in_that_light_whatever_the_photos_is() {
    let (im, lit) = lit_photo(3200., 8.);
    let want = develop_masked(&im, &lit, &[]);
    for (temperature, tint) in [(3200., 8.), (5500., 0.), (9000., -20.)] {
        let (_, photo) = lit_photo(temperature, tint);
        let got = develop_masked(&im, &photo, &[(light(3200., 8.), 1., 255)]);
        let off = furthest(&got, &want);
        assert!(off < 1e-5, "{temperature} K: {off}");
    }
    // The profile's tables blend as at the mask's temperature too, not the photo's.
    let lit = with_hue_tables(lit);
    let want = develop_masked(&im, &lit, &[]);
    for (temperature, tint) in [(5500., 0.), (9000., -20.)] {
        let photo = with_hue_tables(lit_photo(temperature, tint).1);
        let got = develop_masked(&im, &photo, &[(light(3200., 8.), 1., 255)]);
        let off = furthest(&got, &want);
        assert!(off < 1e-4, "{temperature} K with tables: {off}");
    }
    // The test photo does show a white balance change.
    let (_, photo) = lit_photo(5500., 0.);
    assert!(furthest(&develop_masked(&im, &photo, &[]), &want) > 0.05);
}
#[test]
fn overlapping_mask_lights_share_a_pixel_instead_of_adding_up() {
    let (im, photo) = lit_photo(5500., 0.);
    let tungsten = light(3200., 8.);
    let one = develop_masked(&im, &photo, &[(tungsten, 1., 255)]);
    for masks in [
        // The same light twice, in full and across a seam.
        vec![(tungsten, 1., 255), (tungsten, 1., 255)],
        vec![(tungsten, 1., 100), (tungsten, 1., 155)],
        // An Amount past 100 goes no further than the light.
        vec![(tungsten, 2., 255)],
    ] {
        let off = furthest(&develop_masked(&im, &photo, &masks), &one);
        assert!(off < 1e-5, "{masks:?}: {off}");
    }
    // Two lights give something between them, whichever mask is first.
    let (a, b) = ((tungsten, 1., 255), (light(8000., 0.), 1., 255));
    let both = develop_masked(&im, &photo, &[a, b]);
    assert!(furthest(&both, &develop_masked(&im, &photo, &[b, a])) < 1e-5);
    assert!(furthest(&both, &one) > 0.01);
    // At part weight the photo's own white balance takes the rest.
    let none = develop_masked(&im, &photo, &[]);
    let half = develop_masked(&im, &photo, &[(tungsten, 1., 128)]);
    for ((half, none), one) in half
        .iter()
        .flatten()
        .zip(none.iter().flatten())
        .zip(one.iter().flatten())
    {
        assert!(*half >= none.min(*one) - 1e-4 && *half <= none.max(*one) + 1e-4);
    }
}
#[test]
fn a_mask_light_does_nothing_where_kelvin_means_nothing() {
    let (mut im, photo) = lit_photo(5500., 0.);
    im.metadata.monochrome = true;
    let plain = develop_masked(&im, &photo, &[]);
    let masked = develop_masked(&im, &photo, &[(light(3200., 8.), 1., 255)]);
    assert!(furthest(&masked, &plain) < 1e-6);
    im.metadata.monochrome = false;
    im.metadata.source = crate::camera_data::Source::Rendered;
    let r = Recipe::for_rendered(&im.metadata);
    let plain = develop_masked(&im, &r, &[]);
    let masked = develop_masked(&im, &r, &[(light(3200., 8.), 1., 255)]);
    assert!(furthest(&masked, &plain) < 1e-6);
}
/// Near the hottest white balance a photo takes, relative Temp does less, and a switch to
/// kelvin goes no further than it did.
#[test]
fn switching_a_mask_to_kelvin_keeps_its_look_in_a_very_cool_light() {
    for at in [20000., 50000.] {
        let (im, photo) = lit_photo(at, 0.);
        for temperature in [-0.5, 0.5, 1.] {
            let mut mask = MaskGroup::default();
            mask.adjust.temperature = temperature;
            let relative = develop_masked(&im, &photo, &[(mask.adjust, 1., 255)]);
            mask.use_kelvin(photo.temperature, photo.tint);
            let kelvin = develop_masked(&im, &photo, &[(mask.adjust, 1., 255)]);
            let off = apart(&relative, &kelvin);
            // The profile's matrix alone follows the light by up to 0.0045 here; a step
            // not held to what relative Temp does is 0.012 off.
            assert!(off < 6e-3, "{temperature} at {at} K: {off}");
        }
    }
}
/// Switching a mask's relative Temp and Tint to kelvin keeps its look: what is left is the
/// profile's matrix, which follows a light but not relative sliders. Under an Amount of
/// 100 the two also fade differently (a light blends, a relative gain shrinks), so only
/// full ones are held to this.
#[test]
fn switching_a_mask_to_kelvin_keeps_its_look() {
    let (im, photo) = lit_photo(5200., 5.);
    let plain = develop_masked(&im, &photo, &[]);
    for (temperature, tint) in [(0.5, 0.), (-0.5, 0.), (0., 0.4), (0.3, -0.3), (-1., 0.)] {
        for amount in [1., 1.5] {
            let mut mask = MaskGroup {
                amount,
                ..Default::default()
            };
            mask.adjust.temperature = temperature;
            mask.adjust.tint = tint;
            let relative = develop_masked(&im, &photo, &[(mask.adjust, amount, 255)]);
            mask.use_kelvin(photo.temperature, photo.tint);
            let kelvin = develop_masked(&im, &photo, &[(mask.adjust, amount, 255)]);
            let moved = apart(&relative, &plain);
            let off = apart(&relative, &kelvin);
            assert!(
                off < 0.25 * moved,
                "{temperature} {tint} x{amount}: {off} of {moved}"
            );
        }
    }
}

/// A colorful photo, its hue turning from left to right.
fn colors(width: u32, height: u32) -> CameraImage {
    let mut im = image(width, height);
    im.pixels = (0..width * height)
        .map(|i| {
            let hue = (i % width) as f32 / width as f32 * std::f32::consts::TAU;
            crate::color::hsv::hsv_to_rgb(hue, 0.6, 0.3)
        })
        .collect();
    im
}
/// A mask over the top half of the photo, full above and nothing below.
fn top_half() -> MaskGroup {
    MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.499],
            to: [0.5, 0.501],
        })],
        ..Default::default()
    }
}
/// A mask over the whole photo.
fn everywhere() -> MaskGroup {
    MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 3.],
            to: [0.5, 3.1],
        })],
        ..Default::default()
    }
}
fn rendered(im: &CameraImage, r: &Recipe) -> Vec<[f32; 3]> {
    crate::develop::render(im, &r.checked().unwrap(), 0, Cancel::NEVER)
        .unwrap()
        .pixels
}
fn assert_close(a: &[[f32; 3]], b: &[[f32; 3]], what: &str) {
    assert_eq!(a.len(), b.len());
    for (i, (p, q)) in a.iter().zip(b).enumerate() {
        assert!(
            (0..3).all(|c| (p[c] - q[c]).abs() < 1e-4),
            "{what} at {i}: {p:?} {q:?}"
        );
    }
}
/// The swatch of what the photo shows at `u`, moved by `shift`.
fn picked(
    im: &CameraImage,
    r: &Recipe,
    u: f32,
    shift: [f32; 3],
) -> crate::model::point_color::PointColor {
    let source = crate::develop::quality::point_color_pick(im, r, u, 0.25, Cancel::NEVER).unwrap();
    crate::model::point_color::PointColor {
        shift,
        ..crate::model::point_color::PointColor::sampled(source)
    }
}

/// A mask's Point Color renders inside the mask what the photo's own renders there and
/// leaves the rest alone; the mask's Amount scales its shifts and its weight blends the
/// result. Black & white leaves it out, as it does the photo's.
#[test]
fn mask_point_color_renders_as_the_photos_own_inside_the_mask() {
    let im = colors(64, 32);
    let plain = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    let swatch = picked(&im, &plain, 0.3, [0.4, 0.5, -0.4]);
    let before = rendered(&im, &plain);
    let mut global = plain.clone();
    global.point_colors = vec![swatch];
    let global_pixels = rendered(&im, &global);
    assert_ne!(global_pixels, before);

    let mut masked = plain.clone();
    masked.masks = vec![MaskGroup {
        point_colors: vec![swatch],
        ..top_half()
    }];
    let out = rendered(&im, &masked);
    assert_close(&out[..64 * 15], &global_pixels[..64 * 15], "inside");
    assert_eq!(out[64 * 17..], before[64 * 17..], "outside");

    // Amount 50 is half of each shift.
    masked.masks[0].amount = 0.5;
    let mut half = plain.clone();
    half.point_colors = vec![swatch.scaled(0.5)];
    assert_close(
        &rendered(&im, &masked)[..64 * 15],
        &rendered(&im, &half)[..64 * 15],
        "Amount 50",
    );
    let mut gray = plain.clone();
    gray.effects.monochrome = true;
    masked.effects.monochrome = true;
    assert_close(
        &rendered(&im, &masked),
        &rendered(&im, &gray),
        "black & white",
    );
    // Within reach of a soft edge the result lies between the two.
    let mut soft = plain.clone();
    soft.masks = vec![MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 0.],
            to: [0.5, 1.],
        })],
        point_colors: vec![swatch],
        ..Default::default()
    }];
    let (before, out) = (rendered(&im, &plain), rendered(&im, &soft));
    let change = |row: usize| {
        let i = row * 64 + 19;
        (0..3)
            .map(|c| (out[i][c] - before[i][c]).abs())
            .sum::<f32>()
    };
    assert!(change(1) > change(16) && change(16) > change(29), "fades");
}

/// Masks' swatches run in the order of the mask list, each on what the ones before
/// left, after the photo's own.
#[test]
fn mask_point_colors_run_in_mask_order_after_the_photos() {
    let im = colors(64, 32);
    let mut plain = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    let swatches = [
        picked(&im, &plain, 0.3, [0.8, 0., 0.]),
        picked(&im, &plain, 0.35, [0.8, 0.3, 0.]),
        picked(&im, &plain, 0.4, [0., -0.7, 0.4]),
    ];
    let mut global = plain.clone();
    global.point_colors = swatches.to_vec();
    plain.point_colors = vec![swatches[0]];
    plain.masks = swatches[1..]
        .iter()
        .map(|p| MaskGroup {
            point_colors: vec![*p],
            ..everywhere()
        })
        .collect();
    assert_close(&rendered(&im, &plain), &rendered(&im, &global), "in order");
    let in_order = rendered(&im, &plain);
    plain.masks.reverse();
    assert_ne!(rendered(&im, &plain), in_order);
}

/// Visualize Range on a mask's swatch grays what the swatch leaves out and everything
/// outside the mask, and an export never shows it.
#[test]
fn a_masks_visualize_range_grays_the_rest_of_the_photo() {
    use crate::model::point_color::visualize_range;
    let im = colors(64, 32);
    let mut r = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    let swatch = picked(&im, &r, 0.3, [0.; 3]);
    let plain = rendered(&im, &r);
    r.masks = vec![MaskGroup {
        point_colors: visualize_range(&[swatch], 0).unwrap(),
        ..top_half()
    }];
    let out = rendered(&im, &r);
    let chroma =
        |p: [f32; 3]| p.into_iter().fold(0f32, f32::max) - p.into_iter().fold(1f32, f32::min);
    let at = |x: usize, y: usize| out[y * 64 + x];
    assert!(chroma(at(19, 5)) > 0.9 * chroma(plain[5 * 64 + 19]));
    assert!(chroma(at(50, 5)) < 2e-3, "another color");
    assert!(chroma(at(19, 25)) < 2e-3, "outside the mask");

    let export = |r: &Recipe| {
        crate::develop::render_export(
            &im,
            &r.checked().unwrap(),
            None,
            0,
            crate::color::OutputSpace::Srgb,
            Cancel::NEVER,
        )
        .unwrap()
    };
    let unedited = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    assert_eq!(export(&r).pixels(), export(&unedited).pixels());
}

/// A mask's dropper samples the color its next swatch works on: after the photo's
/// swatches, the earlier masks' and its own, and not the later masks'.
#[test]
fn a_masks_dropper_samples_what_its_next_swatch_sees() {
    let im = colors(64, 32);
    let mut r = Recipe::default();
    let gray = picked(&im, &r, 0.3, [0., -1., 0.]);
    let pick = |r: &Recipe, index: usize, v: f32| {
        crate::develop::quality::mask_point_color_pick(&im, r, index, 0.3, v, Cancel::NEVER)
            .unwrap()
    };
    r.masks = vec![everywhere(), top_half(), everywhere()];
    let before = pick(&r, 1, 0.25);
    assert!(
        (0..3).all(|c| (before[c] - gray.source[c]).abs() < 1e-3),
        "{before:?} {gray:?}"
    );
    for (mask, seen) in [(0, true), (1, true), (2, false)] {
        let mut edited = r.clone();
        edited.masks[mask].point_colors = vec![gray];
        for v in [0.25, 0.75] {
            let grayed = pick(&edited, 1, v)[1] < 0.7 * before[1];
            assert_eq!(grayed, seen, "mask {mask} at {v}");
        }
    }
}

/// A mask's Grain adds to the photo's within 0 to 100 and keeps its Size, Roughness and
/// pattern; it renders with the photo's at 0 and leaves the rest of the photo alone.
#[test]
fn mask_grain_changes_the_photos_grain_inside_the_mask() {
    let im = image(64, 32);
    let mut plain = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    plain.effects.grain_size = 0.4;
    plain.effects.grain_roughness = 0.7;
    let with = |grain: f32| {
        let mut r = plain.clone();
        r.effects.grain = grain;
        r
    };
    for (own, mask, amount, total) in [
        (0., 0.5, 1., 0.5),
        (0.3, 0.4, 1., 0.7),
        (0.3, 0.2, 2., 0.7),
        (0.6, -0.6, 1., 0.),
        (0.2, -1., 1., 0.),
        (0.8, 0.8, 1., 1.),
    ] {
        let mut r = with(own);
        r.masks = vec![MaskGroup {
            adjust: LocalAdjust {
                grain: mask,
                ..Default::default()
            },
            amount,
            ..top_half()
        }];
        let out = rendered(&im, &r);
        let what = format!("{own} and {mask}");
        assert_close(
            &out[..64 * 15],
            &rendered(&im, &with(total))[..64 * 15],
            &what,
        );
        assert_eq!(out[64 * 17..], rendered(&im, &with(own))[64 * 17..]);
    }
}
