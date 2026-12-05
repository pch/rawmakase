//! Lightroom's Watermark Editor, as a sheet over the Export dialog: the open
//! photo with the mark on it, and the mark's style, text or image options,
//! shadow and effects. Watermarks are kept as presets, a graphic one with
//! its own copy of the image.
use super::Editor;
use crate::app::shell::dialogs::DialogPurpose;
use crate::app::shell::host::{DialogId, FileFilter, HostRequest};
use crate::app::ui::design::{Tone, button, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{modal_frame, primary_button};
use crate::rendered::unit_to_u8;
use crate::watermark::{self, Align, Anchor, Size, Style, Watermark};
use eframe::egui::{self, Color32, Sense, Vec2};
use std::path::PathBuf;

const WIDTH: f32 = 920.;
const HEIGHT: f32 = 620.;
const PANEL: f32 = 300.;

/// The editor's state while it is open.
pub(super) struct WatermarkEditor {
    pub(super) watermark: Watermark,
    /// The saved preset's name when one is being edited.
    original: Option<String>,
    /// An image chosen for a graphic watermark, copied when it is saved.
    source: Option<PathBuf>,
    /// In-flight host file chooser id for the graphic watermark image, if any.
    picking: Option<DialogId>,
    /// Set by the Choose… button during draw and dispatched after the modal closes its borrow.
    choose_image: bool,
    /// The mark as last drawn for the preview, and what it was drawn from.
    preview: Option<(String, Option<(egui::TextureHandle, egui::Rect)>)>,
    /// The image or font the preview draws with, kept while only the
    /// settings change, and what it was loaded for.
    loaded: Option<(String, watermark::Ready)>,
    notice: Notice,
    /// The saved watermarks: where a kept image is read from.
    marks: watermark::Watermarks,
}
/// What the editor says beside the name field.
#[derive(Default)]
enum Notice {
    #[default]
    None,
    /// Installed fonts are still being listed; the preview waits for them.
    LoadingFonts,
    Error(String),
}
impl Notice {
    fn text(&self) -> &str {
        match self {
            Self::None => "",
            Self::LoadingFonts => "Loading fonts…",
            Self::Error(e) => e,
        }
    }
}
impl WatermarkEditor {
    pub(super) fn new(
        watermark: Watermark,
        marks: watermark::Watermarks,
        ctx: &egui::Context,
    ) -> Self {
        // Installed fonts are listed off the interface thread, which is woken to
        // draw them once they are.
        let ctx = ctx.clone();
        let fonts = marks.fonts().clone();
        std::thread::spawn(move || {
            let _ = fonts.families();
            ctx.request_repaint();
        });
        let original = (!watermark.name.is_empty()).then(|| watermark.name.clone());
        Self {
            watermark,
            original,
            source: None,
            picking: None,
            choose_image: false,
            preview: None,
            loaded: None,
            notice: Notice::None,
            marks,
        }
    }
}

impl Editor {
    pub(super) fn watermark_editor(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        let Some(mut state) = self.exports.watermark_editor.take() else {
            return;
        };
        let photo = self
            .preview
            .texture
            .as_ref()
            .map(|p| (p.id(), p.size_vec2()));
        let mut close = None;
        let mut delete = false;
        let response = egui::Modal::new(egui::Id::new("watermark-editor"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette))
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, "Watermark Editor");
                let (rect, _) = ui.allocate_exact_size(Vec2::new(WIDTH, HEIGHT), Sense::hover());
                ui.painter().text(
                    rect.left_top() + Vec2::new(24., 26.),
                    egui::Align2::LEFT_CENTER,
                    "Watermark Editor",
                    egui::FontId::proportional(text::TITLE),
                    palette.tone(Tone::STRONG),
                );
                let preview = egui::Rect::from_min_max(
                    rect.left_top() + Vec2::new(24., 52.),
                    egui::pos2(rect.right() - PANEL - 40., rect.bottom() - 72.),
                );
                draw_preview(ui, &mut state, preview, photo);
                let panel = egui::Rect::from_min_max(
                    egui::pos2(rect.right() - PANEL - 24., rect.top() + 52.),
                    rect.right_bottom() - Vec2::new(24., 72.),
                );
                let mut content = ui.new_child(egui::UiBuilder::new().max_rect(panel));
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(&mut content, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(space::M, space::S);
                        controls(ui, &mut state);
                    });
                let footer = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 24., rect.bottom() - 56.),
                    egui::pos2(rect.right() - 24., rect.bottom() - 12.),
                );
                let mut bar = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(footer)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                bar.spacing_mut().button_padding = button::DIALOG;
                if primary_button(&mut bar, "Save").clicked() {
                    close = Some(true);
                }
                if bar
                    .add(egui::Button::new("Cancel").min_size(Vec2::new(84., 30.)))
                    .clicked()
                {
                    close = Some(false);
                }
                bar.add_space(space::L);
                bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if state.original.is_some()
                        && ui
                            .add(egui::Button::new("Delete").frame(false))
                            .on_hover_text("Delete this watermark and its image")
                            .clicked()
                    {
                        close = Some(false);
                        delete = true;
                    }
                    ui.label(egui::RichText::new("Name").color(palette.tone(Tone::SECONDARY)));
                    crate::app::ui::widgets::named(
                        ui.add(
                            egui::TextEdit::singleline(&mut state.watermark.name)
                                .desired_width(200.)
                                .hint_text("Watermark name"),
                        ),
                        "Name",
                    );
                    let notice = state.notice.text();
                    if !notice.is_empty() {
                        ui.label(
                            egui::RichText::new(notice)
                                .size(text::LABEL)
                                .color(Color32::from_rgb(230, 120, 100)),
                        );
                    }
                });
            });
        match close.or(response.should_close().then_some(false)) {
            Some(true) => {
                let graphic = state.watermark.style == Style::Graphic;
                let source = state.source.clone().filter(|_| graphic);
                if graphic && source.is_none() && state.watermark.image.is_none() {
                    state.notice = Notice::Error(format!(
                        "Choose a {} image",
                        watermark::image_formats_named()
                    ));
                    self.exports.watermark_editor = Some(state);
                    return;
                }
                let saved = self.watermarks().save(
                    &state.watermark,
                    state.original.as_deref(),
                    source.as_deref(),
                );
                match saved {
                    Ok(saved) => {
                        // Export with Previous follows a renamed watermark.
                        if let Some(old) = &state.original
                            && *old != saved.name
                        {
                            self.update_previous(old, |previous| {
                                previous.watermark_name = saved.name.clone();
                            });
                        }
                        self.exports.draft.watermark = true;
                        self.exports.draft.watermark_name = saved.name;
                        self.exports.watermarks = self.watermarks().presets();
                    }
                    Err(e) => {
                        state.notice = Notice::Error(format!("{e:#}"));
                        self.exports.watermark_editor = Some(state);
                    }
                }
            }
            Some(false) if delete => {
                let original = state.original.clone().unwrap_or_default();
                let saved = self
                    .exports
                    .watermarks
                    .iter()
                    .find(|w| w.name == original)
                    .cloned();
                if let Some(w) = saved
                    && let Err(e) = self.watermarks().delete(&w)
                {
                    // Nothing else changes; the editor stays open to say so.
                    state.notice = Notice::Error(format!("Not deleted: {e:#}"));
                    self.exports.watermark_editor = Some(state);
                    return;
                }
                // A deleted watermark is never swapped for another.
                if self.exports.draft.watermark_name == original {
                    self.exports.draft.watermark = false;
                    self.exports.draft.watermark_name = watermark::SIMPLE_COPYRIGHT.into();
                }
                // Export with Previous neither uses it.
                self.update_previous(&original, |previous| {
                    previous.watermark = false;
                    previous.watermark_name = watermark::SIMPLE_COPYRIGHT.into();
                });
                self.exports.watermarks = self.watermarks().presets();
            }
            Some(false) => {}
            None => {
                let choose_image = std::mem::take(&mut state.choose_image);
                self.exports.watermark_editor = Some(state);
                if choose_image {
                    self.choose_watermark_image();
                }
            }
        }
    }

    /// Opens the host file chooser for a graphic watermark image.
    pub(in crate::app) fn choose_watermark_image(&mut self) {
        if self
            .exports
            .watermark_editor
            .as_ref()
            .is_none_or(|state| state.picking.is_some())
        {
            return;
        }
        let id = self.request_file_dialog(
            HostRequest::PickFile {
                title: None,
                directory: None,
                filters: vec![FileFilter::new(
                    watermark::image_formats_named(),
                    &watermark::image_extensions(),
                )],
                multiple: false,
            },
            DialogPurpose::WatermarkImage,
            crate::app::shell::host::DialogOrigin::MainWindow,
        );
        if let Some(state) = self.exports.watermark_editor.as_mut() {
            state.picking = Some(id);
        }
    }

    /// Applies the host file chooser result for a graphic watermark image when
    /// `id` matches the editor's active request.
    pub(in crate::app) fn finish_watermark_image_pick(
        &mut self,
        id: DialogId,
        path: Option<PathBuf>,
    ) {
        let Some(state) = self.exports.watermark_editor.as_mut() else {
            return;
        };
        if state.picking != Some(id) {
            return;
        }
        state.picking = None;
        if let Some(path) = path {
            state.source = Some(path);
            state.watermark.style = Style::Graphic;
            state.preview = None;
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn open_watermark_editor_for_test(&mut self) {
        let marks = self.watermarks();
        let ctx = self.context.clone();
        self.exports.watermark_editor =
            Some(WatermarkEditor::new(Watermark::default(), marks, &ctx));
    }

    #[cfg(test)]
    pub(in crate::app) fn watermark_editor_source_for_test(&self) -> Option<&std::path::Path> {
        self.exports
            .watermark_editor
            .as_ref()
            .and_then(|s| s.source.as_deref())
    }
    /// Changes the settings Export with Previous uses, when they use the
    /// watermark `name`.
    fn update_previous(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut crate::export_settings::ExportSettings),
    ) {
        let file = super::settings_file();
        if let Some(mut previous) = crate::export_settings::ExportSettings::load_from(&file)
            && previous.watermark_name == name
        {
            change(&mut previous);
            if let Err(e) = previous.save_to(&file) {
                self.core
                    .messages
                    .fail(format!("Export settings not saved: {e:#}"));
            }
        }
    }
}

/// The open photo with the mark where an export puts it.
fn draw_preview(
    ui: &mut egui::Ui,
    state: &mut WatermarkEditor,
    area: egui::Rect,
    photo: Option<(egui::TextureId, Vec2)>,
) {
    let palette = theme::palette(ui.ctx());
    ui.painter()
        .rect_filled(area, radius::SMALL, palette.tone(Tone::WINDOW));
    let Some((texture, size)) = photo.filter(|(_, s)| s.x > 0. && s.y > 0.) else {
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            "Open a photo to preview the watermark",
            egui::FontId::proportional(text::LABEL),
            palette.tone(Tone::FAINT),
        );
        return;
    };
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let shown = egui::Rect::from_center_size(area.center(), size * scale);
    ui.painter().image(
        texture,
        shown,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
        Color32::WHITE,
    );
    // Drawn again only when the watermark or the preview's size changed.
    let key = format!(
        "{}|{:?}|{}x{}",
        serde_json::to_string(&state.watermark).unwrap_or_default(),
        state.source,
        shown.width().round(),
        shown.height().round()
    );
    if state.preview.as_ref().is_none_or(|(k, _)| *k != key) {
        let mark = mark_texture(ui.ctx(), state, shown);
        // Tried again next frame while fonts are still being listed.
        let loading = mark.is_none() && matches!(state.notice, Notice::LoadingFonts);
        state.preview = (!loading).then_some((key, mark));
    }
    if let Some((_, Some((texture, rect)))) = &state.preview {
        // Cut at the photo's edges, as the export is.
        ui.painter().with_clip_rect(shown).image(
            texture.id(),
            rect.translate(shown.min.to_vec2()),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
    }
}

/// The mark for a photo shown at `shown`'s size, as a texture and where it
/// goes relative to the photo's corner.
fn mark_texture(
    ctx: &egui::Context,
    state: &mut WatermarkEditor,
    shown: egui::Rect,
) -> Option<(egui::TextureHandle, egui::Rect)> {
    let mut w = state.watermark.clone();
    let assets = format!(
        "{:?}|{:?}|{:?}|{}|{}",
        w.style, state.source, w.image, w.family, w.face
    );
    let ready = match &state.loaded {
        Some((key, ready)) if *key == assets => ready.with(&w),
        // An installed font is found once the fonts are listed, off this
        // thread; drawn after that.
        _ if w.style == Style::Text && state.marks.fonts().families_if_listed().is_none() => {
            state.notice = Notice::LoadingFonts;
            return None;
        }
        _ => {
            // An image not saved yet is previewed from where it was chosen.
            let loaded = match (&state.source, w.style) {
                (Some(source), Style::Graphic) => {
                    let dir = source.parent()?.to_path_buf();
                    w.image = source.file_name().map(|n| n.to_string_lossy().into_owned());
                    w.ready_in(&dir, state.marks.fonts())
                }
                _ => w.ready(&state.marks),
            };
            match loaded {
                Ok(r) => {
                    state.loaded = Some((assets, r.clone()));
                    r
                }
                Err(e) => {
                    state.notice = Notice::Error(format!("{e:#}"));
                    return None;
                }
            }
        }
    };
    state.notice = Notice::None;
    let (pw, ph) = (shown.width().round() as u32, shown.height().round() as u32);
    let placed = ready.place(pw.max(1), ph.max(1))?;
    let pixels: Vec<Color32> = placed
        .rgba
        .iter()
        .map(|[r, g, b, a]| {
            Color32::from_rgba_unmultiplied(
                unit_to_u8(*r),
                unit_to_u8(*g),
                unit_to_u8(*b),
                unit_to_u8(*a),
            )
        })
        .collect();
    let image = egui::ColorImage {
        size: [placed.width, placed.height],
        source_size: Vec2::new(placed.width as f32, placed.height as f32),
        pixels,
    };
    let texture = ctx.load_texture("watermark-preview", image, egui::TextureOptions::LINEAR);
    let rect = egui::Rect::from_min_size(
        egui::pos2(placed.x as f32, placed.y as f32),
        Vec2::new(placed.width as f32, placed.height as f32),
    );
    Some((texture, rect))
}

/// The panel's grid: a label column, then every control from the same x,
/// on rows of one height, so nothing is out of line.
const LABEL: f32 = 76.;
const ROW: f32 = size::FIELD;
const GAP: f32 = space::M;
/// The number box after a slider.
const VALUE: f32 = 48.;

fn heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(space::L);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(text::LABEL),
        theme::palette(ui.ctx()).tone(Tone::TEXT),
    );
    ui.add_space(space::XXS);
}
/// One row: `label` right-aligned in the label column, then `contents`,
/// vertically centered, in the rest of the width.
fn row<R>(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    row_of(ui, label, ROW, contents)
}
fn row_of<R>(
    ui: &mut egui::Ui,
    label: &str,
    height: f32,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + LABEL, rect.top() + ROW / 2.),
        egui::Align2::RIGHT_CENTER,
        label,
        egui::FontId::proportional(text::LABEL),
        theme::palette(ui.ctx()).tone(Tone::SECONDARY),
    );
    let controls = egui::Rect::from_min_max(
        egui::pos2(rect.left() + LABEL + GAP, rect.top()),
        rect.right_bottom(),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_min_height(height);
    contents(&mut child)
}
/// A slider across the row with its value in a box at the right edge.
fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) {
    row(ui, label, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - VALUE - GAP).max(40.);
        crate::app::ui::widgets::named(
            ui.add(egui::Slider::new(value, range.clone()).show_value(false)),
            label,
        );
        crate::app::ui::widgets::named(
            ui.add_sized(
                Vec2::new(VALUE, 20.),
                egui::DragValue::new(value)
                    .range(range)
                    .fixed_decimals(0)
                    .suffix(suffix),
            ),
            label,
        );
    });
}
/// `slider` for a fraction, shown in percent.
fn percent_slider(
    ui: &mut egui::Ui,
    label: &str,
    fraction: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) {
    let mut percent = *fraction * 100.;
    slider(ui, label, &mut percent, range, "%");
    *fraction = percent / 100.;
}
/// Choices side by side, as a segmented control.
fn choices<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    ui.spacing_mut().item_spacing.x = space::XS;
    for (option, text) in options {
        ui.selectable_value(value, *option, *text);
    }
}

/// Style, image or text options, shadow and effects, as Lightroom's
/// editor has them.
fn controls(ui: &mut egui::Ui, state: &mut WatermarkEditor) {
    ui.spacing_mut().item_spacing.y = space::XS;
    let w = &mut state.watermark;
    heading(ui, "Watermark Style");
    row(ui, "", |ui| {
        choices(
            ui,
            &mut w.style,
            &[(Style::Text, "Text"), (Style::Graphic, "Graphic")],
        )
    });
    match w.style {
        Style::Graphic => {
            heading(ui, "Image Options");
            row(ui, "Image", |ui| {
                let name = state
                    .source
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .or_else(|| w.image.clone())
                    .unwrap_or_else(|| format!("A {} image", watermark::image_formats_named()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(state.picking.is_none(), egui::Button::new("Choose…"))
                        .clicked()
                    {
                        state.choose_image = true;
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(name)
                                .size(text::LABEL)
                                .color(theme::palette(ui.ctx()).tone(Tone::LABEL)),
                        )
                        .truncate(),
                    );
                });
            });
        }
        Style::Text => {
            heading(ui, "Text Options");
            row_of(ui, "Text", 52., |ui| {
                crate::app::ui::widgets::named(
                    ui.add_sized(
                        Vec2::new(ui.available_width(), 48.),
                        egui::TextEdit::multiline(&mut w.text).desired_rows(2),
                    ),
                    "Text",
                );
            });
            // Installed fonts are still being listed at first: the system default until then.
            let listed = state.marks.fonts().families_if_listed();
            let system = [watermark::fonts::system()];
            let families: &[watermark::fonts::Family] = listed.unwrap_or(&system);
            row(ui, "Font", |ui| {
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown_of_height(ui, "watermark-font", ROW)
                        .width(ui.available_width())
                        .selected_text(&w.family)
                        .show_ui(ui, |ui| {
                            for f in families {
                                if ui.selectable_label(w.family == f.name, &f.name).clicked() {
                                    w.family = f.name.clone();
                                    w.face =
                                        f.faces.first().map(|x| x.name.clone()).unwrap_or_default();
                                }
                            }
                        }),
                    "Font",
                );
            });
            row(ui, "Style", |ui| {
                let faces = families
                    .iter()
                    .find(|f| f.name == w.family)
                    .map(|f| f.faces.clone())
                    .unwrap_or_default();
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown_of_height(ui, "watermark-face", ROW)
                        .width(ui.available_width())
                        .selected_text(&w.face)
                        .show_ui(ui, |ui| {
                            for face in &faces {
                                ui.selectable_value(&mut w.face, face.name.clone(), &face.name);
                            }
                        }),
                    "Style",
                );
            });
            row(ui, "Align", |ui| {
                choices(
                    ui,
                    &mut w.align,
                    &[
                        (Align::Left, "Left"),
                        (Align::Center, "Center"),
                        (Align::Right, "Right"),
                    ],
                )
            });
            row(ui, "Color", |ui| {
                // The picker in sRGB, as the color is stored and laid over
                // the photo.
                let mut srgb = w.color.map(unit_to_u8);
                if crate::app::ui::widgets::named(ui.color_edit_button_srgb(&mut srgb), "Color")
                    .changed()
                {
                    w.color = srgb.map(|c| c as f32 / 255.);
                }
            });
            heading(ui, "Shadow");
            row(ui, "", |ui| {
                ui.checkbox(&mut w.shadow.enabled, "Drop shadow")
            });
            ui.add_enabled_ui(w.shadow.enabled, |ui| {
                percent_slider(ui, "Opacity", &mut w.shadow.opacity, 0.0..=100.);
                percent_slider(ui, "Offset", &mut w.shadow.offset, 0.0..=40.);
                percent_slider(ui, "Radius", &mut w.shadow.radius, 0.0..=40.);
                slider(ui, "Angle", &mut w.shadow.angle, -180.0..=180., "°");
            });
        }
    }
    heading(ui, "Watermark Effects");
    percent_slider(ui, "Opacity", &mut w.opacity, 0.0..=100.);
    row(ui, "Size", |ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let proportional = matches!(w.size, Size::Proportional(_));
        if ui.selectable_label(proportional, "Proportional").clicked() && !proportional {
            w.size = Size::default();
        }
        ui.selectable_value(&mut w.size, Size::Fit, "Fit");
        ui.selectable_value(&mut w.size, Size::Fill, "Fill");
    });
    // Always a row, so choosing Fit or Fill moves nothing below.
    let mut percent = match w.size {
        Size::Proportional(p) => p,
        _ => 0.2,
    };
    ui.add_enabled_ui(matches!(w.size, Size::Proportional(_)), |ui| {
        percent_slider(ui, "Amount", &mut percent, 1.0..=100.);
    });
    if let Size::Proportional(p) = &mut w.size {
        *p = percent;
    }
    heading(ui, "Inset");
    percent_slider(ui, "Horizontal", &mut w.inset[0], 0.0..=50.);
    percent_slider(ui, "Vertical", &mut w.inset[1], 0.0..=50.);
    heading(ui, "Position");
    row_of(ui, "Anchor", 3. * 20. + 4., |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(space::S, space::XXS);
            for v in 0..3 {
                ui.horizontal(|ui| {
                    for h in 0..3 {
                        let place = match (v, h) {
                            (1, 1) => "Center".to_string(),
                            _ => format!(
                                "{} {}",
                                ["Top", "Middle", "Bottom"][v as usize],
                                ["Left", "Center", "Right"][h as usize]
                            ),
                        };
                        crate::app::ui::widgets::named(
                            ui.radio_value(&mut w.anchor, Anchor(h, v), ""),
                            &format!("Anchor {place}"),
                        );
                    }
                });
            }
        });
    });
    row(ui, "Rotate", |ui| {
        if crate::app::ui::widgets::named(
            ui.add(egui::Button::new("⟲").frame(false)),
            "Rotate left",
        )
        .on_hover_text("Rotate left")
        .clicked()
        {
            w.rotation = (w.rotation + 1) % 4;
        }
        if crate::app::ui::widgets::named(
            ui.add(egui::Button::new("⟳").frame(false)),
            "Rotate right",
        )
        .on_hover_text("Rotate right")
        .clicked()
        {
            w.rotation = (w.rotation + 3) % 4;
        }
    });
}
