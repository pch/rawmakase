//! The vectorscope's card under the histogram: the whole photo's chroma as a
//! glowing trace, each part in its own hue, on a graticule of the Rec. 709 color
//! bar targets at 75% and 100%, with the skin tone line. Its menu shows the line,
//! zooms to twice the scale or hides the card.
use crate::app::Editor;
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{context_menu, menu_item, menu_separator, menu_width};
use crate::rendered::{VECTORSCOPE_CELLS, Vectorscope, chroma};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The skin tone line's angle, in degrees counterclockwise from +Cb. It is the
/// NTSC I axis, which broadcast and grading scopes keep on Rec. 709 scopes: skin of
/// every complexion falls near it, differing in saturation more than in hue.
pub(in crate::app) const SKIN_TONE_DEGREES: f32 = 123.;
/// The longest side the scope takes, so it doesn't push the panels far down in
/// a wide panel.
const MAX_SIDE: f32 = 236.;
/// The color bar targets in the order a scope labels them, clockwise from red's
/// eleven o'clock: their encoded sRGB at 100% and their labels.
const TARGETS: [([f32; 3], &str); 6] = [
    ([1., 0., 0.], "R"),
    ([1., 0., 1.], "Mg"),
    ([0., 0., 1.], "B"),
    ([0., 1., 1.], "Cy"),
    ([0., 1., 0.], "G"),
    ([1., 1., 0.], "Yl"),
];
/// The skin tone line's color: a warm, light tone that reads on the trace.
const SKIN_LINE: Color32 = Color32::from_rgba_premultiplied(150, 114, 90, 160);
/// The share of the scope's side Cb and Cr from -0.5 to 0.5 take, leaving a
/// margin for the targets at the edge.
const INSET: f32 = 0.94;

/// How many points one unit of Cb or Cr spans in `plot`, the square the scope
/// fills: Cb ±0.5 across nearly all of it ([`INSET`]), or ±0.25 `zoomed`.
fn scale(plot: Rect, zoomed: bool) -> f32 {
    plot.width() * INSET * if zoomed { 2. } else { 1. }
}
/// Where the scope's chroma `[Cb, Cr]` falls in `plot`, Cr up.
fn at(plot: Rect, zoomed: bool, [cb, cr]: [f32; 2]) -> Pos2 {
    plot.center() + Vec2::new(cb, -cr) * scale(plot, zoomed)
}

/// The trace of `scope` as an image the size of its grid, or of its middle half
/// `zoomed`: each cell's light by how many pixels it holds, on a logarithmic
/// scale up to its busiest cells', and its color the hue of its chroma, white
/// near the centre. Premultiplied, so it adds light over the well behind it.
pub(in crate::app) fn trace_image(scope: &Vectorscope, zoomed: bool) -> egui::ColorImage {
    let n = VECTORSCOPE_CELLS;
    let (from, size) = if zoomed { (n / 4, n / 2) } else { (0, n) };
    let cells = scope.cells();
    let full = busiest(cells);
    let ln_scale = (1. + TRACE_GAIN).ln();
    let mut pixels = Vec::with_capacity(size * size);
    for row in from..from + size {
        for col in from..from + size {
            let d = cells[row * n + col];
            if d <= 0. || full <= 0. {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            let light = ((1. + TRACE_GAIN * d / full).ln() / ln_scale).min(1.);
            let cb = (col as f32 + 0.5) / n as f32 - 0.5;
            let cr = 0.5 - (row as f32 + 0.5) / n as f32;
            let [r, g, b] = hue_color([cb, cr]).map(|v| v * light);
            pixels.push(Color32::from_rgba_premultiplied(
                (r * 255. + 0.5) as u8,
                (g * 255. + 0.5) as u8,
                (b * 255. + 0.5) as u8,
                (light * 255. + 0.5) as u8,
            ));
        }
    }
    egui::ColorImage::new([size, size], pixels)
}
/// How much the logarithmic scale lifts sparse cells: a cell with a
/// hundredth of the busiest cells' pixels shows at about a quarter of their
/// light, one with a thousandth at a twentieth.
const TRACE_GAIN: f32 = 400.;

/// The trace's full light: the share of pixels its busiest cells hold, the 99.5th
/// percentile of the cells holding any, so one flat color doesn't dim the rest.
fn busiest(cells: &[f32]) -> f32 {
    let mut held: Vec<f32> = cells.iter().copied().filter(|d| *d > 0.).collect();
    if held.is_empty() {
        return 0.;
    }
    let k = ((held.len() - 1) as f32 * 0.995) as usize;
    *held.select_nth_unstable_by(k, f32::total_cmp).1
}

/// The trace's color at chroma `[Cb, Cr]`: the hue there at a fixed lightness,
/// blending to a light neutral towards the centre, where hue means little.
fn hue_color([cb, cr]: [f32; 2]) -> [f32; 3] {
    let radius = cb.hypot(cr);
    let neutral = [0.86; 3];
    if radius < 1e-6 {
        return neutral;
    }
    // Rec. 709's inverse at Y′ 0.6, with the chroma pushed to a vivid 0.3.
    let (cb, cr) = (cb / radius * 0.3, cr / radius * 0.3);
    let y = 0.6;
    let r = y + 1.5748 * cr;
    let b = y + 1.8556 * cb;
    let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
    let hue = [r, g, b].map(|v| v.clamp(0., 1.));
    let t = (radius / 0.12).min(1.) * 0.85;
    [0, 1, 2].map(|c| neutral[c] + (hue[c] - neutral[c]) * t)
}

impl Editor {
    /// The vectorscope's card: the trace of the shown edit's whole photo on its
    /// graticule, square, as wide as the panel allows. A right-click opens its menu.
    pub(in crate::app) fn vectorscope_ui(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let side = ui.available_width().min(MAX_SIDE);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), side), Sense::hover());
        let plot = Rect::from_center_size(row.center(), Vec2::splat(side));
        let response = ui
            .interact(plot, ui.id().with("vectorscope"), Sense::click())
            .on_hover_text(
                "Vectorscope of the whole photo: hue around the circle, saturation out \
                 from the centre, in Rec. 709. Boxes mark the color bars at 75%, dots at \
                 100%; the line marks skin tones.",
            );
        let view = self.view.vectorscope;
        let painter = ui.painter_at(plot);
        painter.rect_filled(plot, radius::SMALL, palette.tone(Tone::WELL));
        let centre = plot.center();
        let scale = scale(plot, view.zoomed);
        let grid = Stroke::new(1., palette.tone(Tone::CARD));
        let rim = Stroke::new(1., palette.tone(Tone::OUTLINE));
        // The axes, the ring at half the scale's reach and the rim at its full
        // reach, ticked every 10°.
        let reach = 0.5 * scale;
        painter.line_segment([centre - Vec2::X * reach, centre + Vec2::X * reach], grid);
        painter.line_segment([centre - Vec2::Y * reach, centre + Vec2::Y * reach], grid);
        painter.circle_stroke(centre, 0.25 * scale, grid);
        painter.circle_stroke(centre, reach, rim);
        for degrees in (0..360).step_by(10) {
            let ray = Vec2::angled(-(degrees as f32).to_radians());
            let tick = if degrees % 30 == 0 { 5. } else { 3. };
            painter.line_segment([centre + ray * reach, centre + ray * (reach - tick)], rim);
        }

        let due = self.vectorscope_due();
        let ctx = ui.ctx().clone();
        let trace = self.vectorscope.trace(due, view.zoomed, |scope| {
            let image = trace_image(scope, view.zoomed);
            ctx.load_texture("vectorscope", image, egui::TextureOptions::LINEAR)
        });
        if let Some(texture) = trace {
            // The image spans Cb ±0.5, or its middle half zoomed: the same size.
            let shown = Rect::from_center_size(centre, Vec2::splat(plot.width() * INSET));
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
            painter.image(texture.id(), shown, uv, Color32::WHITE);
        }

        if view.skin_line {
            let angle = SKIN_TONE_DEGREES.to_radians();
            let end = at(plot, view.zoomed, [0.5 * angle.cos(), 0.5 * angle.sin()]);
            painter.line_segment([centre, end], Stroke::new(1., SKIN_LINE));
        }
        let target = Stroke::new(1., palette.tone(Tone::MUTED));
        let label = palette.tone(Tone::MUTED);
        for (rgb, name) in TARGETS {
            let full = chroma(rgb);
            let bars = chroma(rgb.map(|v| v * 0.75));
            let box_at = at(plot, view.zoomed, bars);
            painter.rect_stroke(
                Rect::from_center_size(box_at, Vec2::splat(7.)),
                0.,
                target,
                egui::StrokeKind::Middle,
            );
            let dot = at(plot, view.zoomed, full);
            painter.circle_filled(dot, 1.5, label);
            // The label beside the 75% box, away from the centre: the 100%
            // targets of green and magenta lie too near the scope's edge.
            let out = (box_at - centre).normalized();
            painter.text(
                box_at + out * 12.,
                egui::Align2::CENTER_CENTER,
                name,
                egui::FontId::proportional(text::MICRO),
                label,
            );
        }
        if view.zoomed {
            painter.text(
                plot.right_top() + Vec2::new(-5., 4.),
                egui::Align2::RIGHT_TOP,
                "2×",
                egui::FontId::proportional(text::MICRO),
                palette.tone(Tone::LABEL),
            );
        }

        context_menu(&response, |ui| {
            menu_width(ui, 200.);
            ui.spacing_mut().item_spacing.y = 0.;
            let view = &mut self.view.vectorscope;
            if menu_item(ui, "Skin Tone Line", "", true, view.skin_line) {
                view.skin_line = !view.skin_line;
                ui.close();
            }
            if menu_item(ui, "Zoom 2×", "", true, view.zoomed) {
                view.zoomed = !view.zoomed;
                ui.close();
            }
            menu_separator(ui);
            if menu_item(ui, "Hide Vectorscope", "", true, false) {
                view.shown = false;
                ui.close();
            }
        });
        if response.double_clicked() {
            self.view.vectorscope.zoomed = !self.view.vectorscope.zoomed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The color bar targets land where a Rec. 709 scope draws them: 100% red at
    /// 103°, within the ring of full saturation's reach, 75% three quarters out.
    #[test]
    fn targets_sit_at_their_rec709_angles() {
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let red = at(plot, false, chroma([1., 0., 0.])) - plot.center();
        let degrees = (-red.y).atan2(red.x).to_degrees();
        assert!((degrees - 102.9).abs() < 0.1, "{degrees}");
        let bars = at(plot, false, chroma([0.75, 0., 0.])) - plot.center();
        assert!((bars.length() / red.length() - 0.75).abs() < 1e-4);
        // Twice the scale: twice as far out.
        let zoomed = at(plot, true, chroma([0.75, 0., 0.])) - plot.center();
        assert!((zoomed.length() / bars.length() - 2.).abs() < 1e-4);
        // Every target stays in the scope at its usual scale.
        for (rgb, name) in TARGETS {
            assert!(plot.contains(at(plot, false, chroma(rgb))), "{name}");
        }
        // The skin tone line runs between red and yellow, nearer red.
        let yellow = chroma([1., 1., 0.]);
        let yellow = yellow[1].atan2(yellow[0]).to_degrees();
        assert!(degrees < SKIN_TONE_DEGREES && SKIN_TONE_DEGREES < yellow);
    }

    /// The trace lights each cell by its pixels, on a scale up to its busiest
    /// cells', so one flat color doesn't hide the rest; it is clear where there
    /// are none and keeps its hue: red's cells are red, gray's are neutral.
    #[test]
    fn the_trace_shows_sparse_colors_beside_a_flat_one() {
        let mut pixels = vec![[0.5f32; 3]; 10_000];
        pixels.extend([[0.9, 0.2, 0.2]; 100]);
        let scope = Vectorscope::of(&pixels);
        let image = trace_image(&scope, false);
        assert_eq!(image.size, [VECTORSCOPE_CELLS; 2]);
        let pixel = |rgb: [f32; 3]| {
            let (x, y) = Vectorscope::position(chroma(rgb));
            let last = VECTORSCOPE_CELLS - 1;
            image.pixels[(y as usize).min(last) * VECTORSCOPE_CELLS + (x as usize).min(last)]
        };
        let gray = pixel([0.5; 3]);
        let red = pixel([0.9, 0.2, 0.2]);
        assert!(gray.a() > 200, "{gray:?}");
        assert!(
            red.a() > 30,
            "a hundredth of the photo still shows: {red:?}"
        );
        assert!(red.r() > red.g() + 20 && red.r() > red.b() + 20, "{red:?}");
        assert!(gray.r().abs_diff(gray.b()) < 8, "{gray:?}");
        assert_eq!(pixel([0., 1., 1.]), Color32::TRANSPARENT);
        // Zoomed, the middle half fills the image.
        assert_eq!(trace_image(&scope, true).size, [VECTORSCOPE_CELLS / 2; 2]);
        // An empty scope is clear.
        let empty = trace_image(&Vectorscope::of(&[]), false);
        assert!(empty.pixels.iter().all(|p| *p == Color32::TRANSPARENT));
    }

    /// A synthetic photo of linear camera RGB: skin, sky, foliage, a gray ramp and
    /// a strip of every hue, with a little deterministic noise.
    fn scene() -> std::sync::Arc<crate::camera_data::CameraImage> {
        let (width, height) = (240u32, 160u32);
        let metadata = crate::camera_data::Metadata {
            width,
            height,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let pixels = (0..width * height)
            .map(|i| {
                let (x, y) = (
                    (i % width) as f32 / width as f32,
                    (i / width) as f32 / height as f32,
                );
                let n = 1. + 0.25 * noise();
                let base: [f32; 3] = if y < 0.12 {
                    // Every hue, at full saturation.
                    let h = x * 6.;
                    let c = |k: f32| (((h + k) % 6. - 3.).abs() - 1.).clamp(0., 1.);
                    [c(0.), c(4.), c(2.)].map(|v| 0.05 + 0.4 * v)
                } else if x < 0.45 {
                    // Skin, lit from the side.
                    let l = 0.5 + 0.5 * x / 0.45;
                    [0.56, 0.3, 0.19].map(|v| v * l)
                } else if y < 0.5 {
                    [0.12, 0.22, 0.5]
                } else if y < 0.8 {
                    [0.08, 0.17, 0.04]
                } else {
                    [x * 0.6; 3]
                };
                base.map(|v| v * n)
            })
            .collect();
        std::sync::Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels,
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
        })
    }

    /// The histogram and the vectorscope under it as Develop's right panel draws
    /// them, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): a typical photo,
    /// zoomed, without the skin tone line, in the narrowest panel, and with no
    /// photo yet.
    #[test]
    fn shots_of_the_vectorscope() {
        use crate::app::develop::vectorscope::VectorscopeView;
        let shown = VectorscopeView {
            shown: true,
            ..Default::default()
        };
        for (name, width, view, photo) in [
            ("vectorscope", 330., shown, true),
            (
                "vectorscope-zoomed",
                300.,
                VectorscopeView {
                    zoomed: true,
                    ..shown
                },
                true,
            ),
            (
                "vectorscope-no-skin-line",
                300.,
                VectorscopeView {
                    skin_line: false,
                    ..shown
                },
                true,
            ),
            ("vectorscope-narrow", 300., shown, true),
            ("vectorscope-no-photo", 300., shown, false),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(width + 20., 420.),
                move |e, _| {
                    e.module = crate::app::Module::Develop;
                    e.view.vectorscope = view;
                    if !photo {
                        return;
                    }
                    let image = scene();
                    e.document.metadata = Some(image.metadata.clone());
                    e.document.set_image(image.clone());
                    let recipe = e.effective_recipe();
                    let recipe = recipe.checked().unwrap();
                    let out = crate::develop::render(
                        &image,
                        &recipe,
                        512,
                        rawmakase_cancel::Cancel::NEVER,
                    )
                    .unwrap();
                    e.preview.histogram = out.histogram();
                    // The worker's first scope, before the shot draws.
                    let start = std::time::Instant::now();
                    while e.vectorscope.shown(e.vectorscope_due()).is_none() {
                        assert!(start.elapsed().as_secs() < 20, "no vectorscope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                },
                move |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        let frame = e.begin_edit_frame();
                        e.scope_cards(ui, photo);
                        e.finish_edit_frame(frame, ctx);
                    });
                },
            );
        }
    }
}
