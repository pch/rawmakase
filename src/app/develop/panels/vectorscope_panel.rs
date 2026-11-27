//! The vectorscope's card under the histogram: the whole photo's chroma as a
//! glowing trace, each part in its own hue, on a quiet graticule: a plain rim, a
//! short tick of each primary's and secondary's color on it keying its
//! direction, a mark at the neutral centre and the skin tone line. While the
//! pointer is over the photo, a ring marks where the pixel under it lands. It has no color bar boxes: a photo is never a test signal,
//! and sRGB output can't break broadcast limits, so they would only be clutter. Its menu shows the line,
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
/// The longest side the scope takes: under twice the histogram's height, so the
/// histogram stays the main instrument and the panels below stay in reach.
const MAX_SIDE: f32 = 180.;
/// The primaries and secondaries clockwise from red's eleven o'clock, by their
/// encoded sRGB: red, magenta, blue, cyan, green and yellow.
const TARGETS: [[f32; 3]; 6] = [
    [1., 0., 0.],
    [1., 0., 1.],
    [0., 0., 1.],
    [0., 1., 1.],
    [0., 1., 0.],
    [1., 1., 0.],
];
/// The path a neutral takes as the light warms or cools: a gray of 20%
/// luminance lit by a blackbody of each temperature (kelvin) and shown on a D65
/// display, as `[Cb, Cr]`. From the Planckian locus (Kang et al. 2002) through
/// sRGB, moved so 6500 K sits on neutral: a blackbody is a little magenta of
/// D65, and the guide is for which way Temp moves a color, not where.
const TEMPERATURE: [(f32, [f32; 2]); 14] = [
    (2000., [-0.2157, 0.1815]),
    (2500., [-0.1552, 0.1279]),
    (3000., [-0.1195, 0.0930]),
    (3500., [-0.0919, 0.0682]),
    (4000., [-0.0692, 0.0495]),
    (4500., [-0.0504, 0.0348]),
    (5000., [-0.0347, 0.0231]),
    (5500., [-0.0214, 0.0138]),
    (6000., [-0.0099, 0.0062]),
    (6500., [0., 0.]),
    (7500., [0.0162, -0.0097]),
    (9000., [0.0341, -0.0197]),
    (11000., [0.0504, -0.0281]),
    (15000., [0.0696, -0.0373]),
];
/// Which way Tint moves a neutral, in degrees counterclockwise from +Cb: D65 moved
/// across the Planckian locus in CIE 1960 uv towards green lands at 235°, towards
/// magenta at 55°.
const TINT_DEGREES: f32 = 55.;
/// How far the tint guide reaches each side of neutral, in Cb and Cr.
const TINT_REACH: f32 = 0.1;

/// How far a target's color key reaches out from the rim, in points.
const KEY_LENGTH: f32 = 4.;
/// How much of a target's own color its key keeps, the rest a mid gray: enough
/// to name the direction, quiet beside the trace.
const KEY_SATURATION: f32 = 0.55;
/// The skin tone line's color: a warm, light tone that reads on the trace.
const SKIN_LINE: Color32 = Color32::from_rgba_premultiplied(150, 114, 90, 160);
/// The share of the scope's side Cb and Cr from -0.5 to 0.5 take, leaving a
/// margin for the targets at the edge.
const INSET: f32 = 0.94;

/// sRGB's limit on the scope: the hexagon through the primaries and
/// secondaries, in [`TARGETS`]' order, as `[Cb, Cr]`. Encoded sRGB is a cube,
/// and Cb and Cr are linear in it, so every color lies within this.
fn gamut() -> [[f32; 2]; 6] {
    TARGETS.map(chroma)
}
/// How far from neutral the gamut reaches in the direction `angle` (radians
/// counterclockwise from +Cb), in Cb and Cr.
fn gamut_reach(angle: f32) -> f32 {
    let d = [angle.cos(), angle.sin()];
    let hex = gamut();
    (0..6)
        .filter_map(|i| {
            let (a, b) = (hex[i], hex[(i + 1) % 6]);
            // The ray t·d meets the edge a + s·(b − a), 0 ≤ s ≤ 1.
            let e = [b[0] - a[0], b[1] - a[1]];
            let det = d[0] * -e[1] + e[0] * d[1];
            if det.abs() < 1e-9 {
                return None;
            }
            let t = (a[0] * -e[1] + e[0] * a[1]) / det;
            let s = (d[0] * a[1] - d[1] * a[0]) / det;
            (t > 0. && (-1e-6..=1. + 1e-6).contains(&s)).then_some(t)
        })
        .fold(f32::INFINITY, f32::min)
}

/// How many points one unit of Cb or Cr spans in `plot`, the square the scope
/// fills: Cb ±0.5 across nearly all of it ([`INSET`]), or ±0.25 `zoomed`.
fn scale(plot: Rect, zoomed: bool) -> f32 {
    plot.width() * INSET * if zoomed { 2. } else { 1. }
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
    let hue = vivid(cr.atan2(cb));
    let t = (radius / 0.12).min(1.) * 0.85;
    [0, 1, 2].map(|c| neutral[c] + (hue[c] - neutral[c]) * t)
}
/// The pure hue in the direction `angle` (radians counterclockwise from +Cb), as
/// encoded sRGB: Rec. 709's inverse of a chroma in that direction, stretched so
/// its channels span 0 to 1, so blue is `[0, 0, 1]` rather than a pastel.
fn vivid(angle: f32) -> [f32; 3] {
    let (cb, cr) = (0.1 * angle.cos(), 0.1 * angle.sin());
    let y = 0.5;
    let r = y + 1.5748 * cr;
    let b = y + 1.8556 * cb;
    let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
    let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
    [r, g, b].map(|v| (v - lo) / (hi - lo).max(1e-6))
}
/// `rgb` (encoded, 0–1) as a color `alpha` opaque.
fn color(rgb: [f32; 3], alpha: f32) -> Color32 {
    let [r, g, b] = rgb.map(|v| (v * 255. + 0.5) as u8);
    Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255. + 0.5) as u8)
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
                 from the centre, in Rec. 709. Ticks of color on the rim key each \
                 direction; the line marks skin tones, and a ring the pixel under the pointer.",
            );
        let view = self.view.vectorscope;
        let painter = ui.painter_at(plot);
        painter.rect_filled(plot, radius::SMALL, palette.tone(Tone::WELL));
        let centre = plot.center();
        let scale = scale(plot, view.zoomed);
        let grid = Stroke::new(1., palette.tone(Tone::CARD));
        let point = |[cb, cr]: [f32; 2], k: f32| centre + Vec2::new(cb, -cr) * scale * k;
        // The rim is sRGB's limit, the gamut hexagon; inside it, the hexagon at
        // half saturation. Zoomed, the half hexagon is the rim, the outermost in
        // view.
        let rim = if view.zoomed { 0.5 } else { 1. };
        let hexagon = |k: f32, stroke: Stroke| {
            let points = gamut().map(|c| point(c, k)).to_vec();
            painter.add(egui::Shape::closed_line(points, stroke));
        };
        if !view.zoomed {
            hexagon(0.5, grid);
        }
        hexagon(rim, Stroke::new(1., palette.tone(Tone::OUTLINE)));
        // White balance's guides through neutral: the path Temp moves a color
        // along, and the line Tint moves it across.
        let temperature: Vec<Pos2> = TEMPERATURE.iter().map(|(_, c)| point(*c, 1.)).collect();
        painter.add(egui::Shape::line(temperature, grid));
        let tint = TINT_DEGREES.to_radians();
        let across = [tint.cos(), tint.sin()].map(|v| v * TINT_REACH);
        painter.line_segment([point(across, 1.), point(across, -1.)], grid);
        // Each corner keyed by a short tick of its muted color just outside the
        // rim, in place of a label.
        for (rgb, corner) in TARGETS.into_iter().zip(gamut()) {
            let at = point(corner, rim);
            let ray = (at - centre).normalized();
            let muted = rgb.map(|v| 0.5 + (v - 0.5) * KEY_SATURATION);
            painter.line_segment(
                [at + ray * 1., at + ray * (1. + KEY_LENGTH)],
                Stroke::new(2., color(muted, 1.)),
            );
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
            let end = gamut_reach(angle) * rim;
            let end = point([angle.cos() * end, angle.sin() * end], 1.);
            painter.line_segment([centre, end], Stroke::new(1., SKIN_LINE));
        }
        // Where the pixel under the pointer lands: a ring a dark edge keeps
        // readable on any trace.
        if let Some(rgb) = self.view.readout.shown {
            let at = point(chroma(rgb), 1.);
            painter.circle_stroke(at, 4., Stroke::new(3., Color32::from_black_alpha(160)));
            painter.circle_stroke(at, 4., Stroke::new(1.5, palette.tone(Tone::BRIGHT)));
        }
        if view.zoomed {
            painter.text(
                // Top left, the one corner no key reaches.
                plot.left_top() + Vec2::new(5., 4.),
                egui::Align2::LEFT_TOP,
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

    /// The rim and the trace share a scale: the trace image spans Cb ±0.5, the
    /// rim's reach, and zoomed its middle half spans the same width, at twice
    /// the scale. The keys and the trace agree on each direction's color, and
    /// the skin tone line runs between red and yellow, nearer red.
    #[test]
    fn the_graticule_agrees_with_the_trace() {
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.));
        let shown = plot.width() * INSET;
        assert!((0.5 * scale(plot, false) - shown / 2.).abs() < 1e-4);
        assert!((0.25 * scale(plot, true) - shown / 2.).abs() < 1e-4);
        // The trace's hue in a target's direction is that target's color.
        for rgb in TARGETS {
            let [cb, cr] = chroma(rgb);
            let hue = vivid(cr.atan2(cb));
            for c in 0..3 {
                assert_eq!(hue[c] > 0.5, rgb[c] > 0.5, "{rgb:?}: {hue:?}");
            }
        }
        let red = chroma([1., 0., 0.]);
        let degrees = red[1].atan2(red[0]).to_degrees();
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
            ("vectorscope-pointer", 330., shown, true),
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
                    if name == "vectorscope-pointer" {
                        // The pointer on the skin, a fifth of the way across.
                        let (x, y) = (out.width / 5, out.height / 2);
                        e.view.readout.shown = Some(out.pixels[(y * out.width + x) as usize]);
                    }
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

    /// Develop's whole window with the vectorscope shown under the histogram, to
    /// judge its weight beside the photo and panels, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]). It drives its own harness, as the whole window
    /// draws from a `Ui`.
    #[test]
    fn shots_of_develop_with_the_vectorscope() {
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("the shots folder");
        let mut editor: Option<Editor> = None;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(1440., 900.))
            .with_pixels_per_point(2.)
            .wgpu()
            .build_ui(move |ui| {
                let e = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                    crate::app::ui::icons::install(ui.ctx());
                    let session = crate::app::preferences::session::Session::default();
                    let mut e = Editor::with_context(ui.ctx(), None, session, None);
                    e.module = crate::app::Module::Develop;
                    e.view.vectorscope.shown = true;
                    e.document.opened_at("/photos/Portrait.ARW".into());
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
                    let photo = egui::ColorImage::from_rgb(
                        [out.width as usize, out.height as usize],
                        &out.rgb8(),
                    );
                    e.preview.texture = Some(
                        ui.ctx()
                            .load_texture("photo", photo, egui::TextureOptions::LINEAR)
                            .into(),
                    );
                    let start = std::time::Instant::now();
                    while e.vectorscope.shown(e.vectorscope_due()).is_none() {
                        assert!(start.elapsed().as_secs() < 20, "no vectorscope");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    e
                });
                e.draw(ui);
            });
        harness.run_steps(6);
        let image = harness.render().expect("wgpu could not draw the shot");
        image
            .save(dir.join("develop-with-vectorscope.png"))
            .expect("the shot");
    }
}
