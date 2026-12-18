use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::catalog::Photo;
use eframe::egui::{self, Color32, Vec2};

/// Lightroom's grid cell styles, cycled with J: compact cells with their
/// number, name, flag and rating; expanded cells, which add a line of file
/// details; or the photos alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Style {
    #[default]
    Compact,
    Expanded,
    Plain,
}
impl Style {
    pub(super) const ALL: [Self; 3] = [Self::Compact, Self::Expanded, Self::Plain];
    pub(super) fn next(self) -> Self {
        match self {
            Self::Compact => Self::Expanded,
            Self::Expanded => Self::Plain,
            Self::Plain => Self::Compact,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Compact => "Compact Cells",
            Self::Expanded => "Expanded Cells",
            Self::Plain => "Photos Only",
        }
    }
    /// A cell's height for its `width`: expanded cells are taller by their
    /// details line.
    pub(super) fn height(self, width: f32) -> f32 {
        match self {
            Self::Expanded => width + DETAILS,
            Self::Compact | Self::Plain => width,
        }
    }
}
/// The height of an expanded cell's details line.
const DETAILS: f32 = 16.;

/// How a grid cell shows its photo.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shown {
    pub mark: super::selection::Mark,
    /// Its place in the grid, from 1.
    pub number: usize,
    pub available: bool,
    /// Its editable preview, when the catalog records one.
    pub copy: Option<CopyState>,
    /// In the Quick Collection.
    pub quick: bool,
    pub style: Style,
    /// File details for an expanded cell, e.g. "6000 × 4000 · 29/06/2016".
    pub details: String,
    /// What its menu acts on.
    pub target: MenuTarget,
    /// The source shows stacks (see `Filters::shows_stacks`).
    pub stacks: bool,
    /// The Collections panel's tree, for Add to Collection.
    pub collections: std::sync::Arc<Vec<super::collections::CollectionNode>>,
    /// The collections the photo is in, for its badge and Go to Collection.
    pub in_collections: Vec<(crate::catalog::CollectionId, String)>,
    /// The source's Remove from Collection entry, if it takes photos out.
    pub remove_from: Option<&'static str>,
    /// The external editors' names, for Edit In.
    pub editors: std::sync::Arc<[String]>,
    /// Extension filter status badge (warning or disabled-extension info), if any.
    pub filter_badge: Option<crate::develop::filters::FilterNotice>,
    /// Its thumbnail doesn't show its edit yet (see [`SyncMark::Updating`]).
    pub pending: bool,
}
/// Draws a grid cell for `photo` with its preview `texture`, `width` points
/// wide. Returns its response, a choice from its menu or badges, and where
/// the preview is drawn, when there is one.
pub(super) fn photo_cell(
    ui: &mut egui::Ui,
    photo: &Photo,
    texture: Option<&egui::TextureHandle>,
    shown: Shown,
    width: f32,
    probe_refusal: impl FnMut(bool) -> Option<super::Refusal>,
) -> (egui::Response, Option<PhotoAction>, Option<egui::Rect>) {
    let palette = theme::palette(ui.ctx());
    let Shown {
        mark,
        number,
        available,
        copy,
        quick,
        style,
        details,
        target,
        stacks,
        collections,
        in_collections,
        remove_from,
        editors,
        filter_badge,
        pending,
    } = shown;
    let stack = photo.stack.filter(|_| stacks);
    use crate::app::library::photo_metadata::label_color;
    use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, style.height(width)), Sense::hover());
    let extras = style != Style::Plain;
    // Selection reveals metadata in the side panel. A stable ID keeps the
    // first right-click menu open when that changes the surrounding widget tree.
    let response = ui.interact(
        rect,
        egui::Id::new(("catalog-photo-cell", photo.id)),
        // Dragged onto a folder, the photos move there.
        Sense::click_and_drag(),
    );
    // Lightroom grid: dark cells separated by thin gutters, a light surround
    // for the selection, and the color label tinting the cell.
    let cell = rect.shrink(1.);
    let selected = mark != super::selection::Mark::None;
    let active = mark == super::selection::Mark::Active;
    // The active photo is lighter than the rest of the selection.
    let base = if active {
        palette.tone(Tone::SECONDARY)
    } else if selected {
        palette.tone(Tone::DISABLED)
    } else if response.hovered() {
        palette.tone(Tone::PRESSED)
    } else {
        palette.tone(Tone::OUTLINE)
    };
    let fill = label_color(&palette, &photo.label).map_or(base, |label| {
        base.lerp_to_gamma(label, if selected { 0.35 } else { 0.22 })
    });
    let painter = ui.painter();
    painter.rect_filled(cell, radius::SMALL, fill);
    painter.rect_stroke(
        cell,
        1.,
        Stroke::new(
            1.,
            palette.tone(match mark {
                super::selection::Mark::Active => Tone::SOFT,
                super::selection::Mark::Selected => Tone::SECONDARY,
                super::selection::Mark::None => Tone::FIELD,
            }),
        ),
        StrokeKind::Inside,
    );
    let ink = palette.tone(if selected { Tone::HOVER } else { Tone::FAINT });
    let header = if extras {
        (width * 0.13).clamp(16., 26.)
    } else {
        4.
    };
    if extras {
        painter.text(
            cell.left_top() + Vec2::new(6., 3.),
            Align2::LEFT_TOP,
            number.to_string(),
            FontId::proportional(header * 0.95),
            palette.tone(if selected {
                Tone::FAINT
            } else {
                Tone::OUTLINE_STRONG
            }),
        );
    }
    // An expanded cell's details, under its number and name.
    let header = if style == Style::Expanded {
        let at = Pos2::new(cell.left() + 7., cell.top() + header + 2.);
        painter
            .with_clip_rect(Rect::from_min_size(
                at,
                Vec2::new(cell.width() - 14., DETAILS),
            ))
            .text(
                at,
                Align2::LEFT_TOP,
                details,
                FontId::proportional(text::MICRO),
                ink,
            );
        header + DETAILS
    } else {
        header
    };
    if extras && width >= 140. {
        let name = painter.layout_no_wrap(
            photo.filename.clone(),
            FontId::proportional(text::MICRO),
            ink,
        );
        let space = (cell.width() * 0.62).min(name.size().x);
        painter
            .with_clip_rect(Rect::from_min_size(
                Pos2::new(cell.right() - 7. - space, cell.top() + 5.),
                Vec2::new(space, 14.),
            ))
            .galley(
                Pos2::new(cell.right() - 7. - space, cell.top() + 5.),
                name,
                ink,
            );
    }
    let footer = if extras { 20. } else { 4. };
    let margin = (width * 0.08).max(8.);
    let area = Rect::from_min_max(
        Pos2::new(cell.left() + margin, cell.top() + header + 4.),
        Pos2::new(cell.right() - margin, cell.bottom() - footer - 2.),
    );
    let mut drawn = None;
    if let Some(texture) = texture {
        let size = texture.size_vec2();
        let scale = (area.width() / size.x).min(area.height() / size.y);
        let image = Rect::from_center_size(area.center(), size * scale);
        drawn = Some(image);
        painter.rect_filled(
            image.expand(1.).translate(Vec2::new(1.5, 2.)),
            0.,
            Color32::from_black_alpha(90),
        );
        painter.image(
            texture.id(),
            image,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
        painter.rect_stroke(
            image,
            0.,
            Stroke::new(1., Color32::from_black_alpha(160)),
            StrokeKind::Outside,
        );
        if photo.master.is_some() {
            copy_badge(painter, &palette, image, fill);
        }
        if let Some(notice) = &filter_badge {
            let badge = filter_badge_paint(painter, &palette, image.right_top(), notice);
            ui.interact(
                badge,
                egui::Id::new(("catalog-filter-badge", photo.id)),
                Sense::hover(),
            )
            .on_hover_text(&notice.message);
        }
    }
    // A thumbnail not drawn yet has nothing to be out of date.
    let updating = (pending && drawn.is_some()).then_some(SyncMark::Updating);
    sync_mark(ui, &palette, cell, fill, photo.id, updating);
    // Lightroom's stack badge, on the photo's upper left corner: a click
    // collapses or expands the stack.
    let mut badge_clicked = false;
    if let Some(place) = stack {
        let corner = texture.map_or(area.left_top(), |t| {
            let size = t.size_vec2();
            let scale = (area.width() / size.x).min(area.height() / size.y);
            Rect::from_center_size(area.center(), size * scale).left_top()
        });
        let badge = stack_badge(painter, &palette, corner, place);
        badge_clicked = ui
            .interact(
                badge,
                egui::Id::new(("catalog-stack-badge", photo.id)),
                Sense::click(),
            )
            .on_hover_text(if place.collapsed {
                "Expand Stack (S)"
            } else {
                "Collapse Stack (S)"
            })
            .clicked();
    }
    if texture.is_none() {
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            if available { &photo.format } else { "Offline" },
            FontId::proportional(text::SMALL),
            ink,
        );
    }
    let mut went_to = None;
    if extras {
        let badges = Badges {
            quick,
            selected,
            available,
            copy,
            ink,
        };
        footer_badges(painter, &palette, cell, footer, photo, badges);
        // Lightroom's collection badge, for a photo in any collection the
        // Quick Collection included (measured in Lightroom Classic 15.6);
        // clicked, it lists them.
        if !in_collections.is_empty() {
            let at = Pos2::new(cell.right() - 24., cell.bottom() - footer / 2. - 1.);
            icons::paint_at(painter, Icon::Collection, at, 11., ink);
            let badge = ui
                .interact(
                    Rect::from_center_size(at, Vec2::splat(14.)),
                    egui::Id::new(("catalog-collection-badge", photo.id)),
                    Sense::click(),
                )
                .on_hover_text("In collections: click to go to one");
            egui::Popup::menu(&badge).show(|ui| {
                if let Some(id) = go_to_menu(ui, &in_collections) {
                    went_to = Some(id);
                    ui.close();
                }
            });
        }
    }
    let action = photo_menu(
        &response,
        photo,
        Presence {
            available,
            copy: copy == Some(CopyState::UpToDate),
        },
        target,
        super::Module::Library,
        stacks,
        MenuCollections {
            tree: &collections,
            photo: &in_collections,
            remove_from,
            editors: &editors,
        },
        probe_refusal,
    );
    let action = action
        .or(badge_clicked.then_some(PhotoAction::StackBadge))
        .or(went_to.map(PhotoAction::GoToCollection));
    (response, action, drawn)
}
/// What a cell's footer shows besides the photo's own flag and rating.
struct Badges {
    quick: bool,
    selected: bool,
    available: bool,
    copy: Option<CopyState>,
    /// The color of the cell's text.
    ink: Color32,
}
/// A photo's editable preview, as its cell shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CopyState {
    UpToDate,
    /// The original came back as another file: built again while it is online.
    OutOfDate,
}
impl CopyState {
    pub(in crate::app) fn of(copy: &crate::catalog::EditablePreview) -> Self {
        if copy.out_of_date {
            Self::OutOfDate
        } else {
            Self::UpToDate
        }
    }
    /// What the cell's hover and the right panel say of it.
    pub(in crate::app) fn text(self) -> &'static str {
        match self {
            Self::UpToDate => "Has an editable preview",
            Self::OutOfDate => "Its editable preview is out of date",
        }
    }
}
/// The footer of a cell with extras: flag, stars, copy name, the Quick
/// Collection marker, the editable preview mark and the offline mark.
fn footer_badges(
    painter: &egui::Painter,
    palette: &theme::Palette,
    cell: egui::Rect,
    footer: f32,
    photo: &Photo,
    badges: Badges,
) {
    use crate::app::library::photo_metadata::flag_icon;
    use egui::{Align2, FontId, Pos2, Rect};
    let Badges {
        quick,
        selected,
        available,
        copy,
        ink,
    } = badges;
    // Lightroom's Quick Collection marker, in the footer's right corner,
    // clear of the file name.
    if quick {
        painter.circle_filled(
            Pos2::new(cell.right() - 10., cell.bottom() - footer / 2. - 1.),
            3.5,
            palette.tone(if selected { Tone::FIELD } else { Tone::TEXT }),
        );
    }
    let y = cell.bottom() - footer / 2. - 1.;
    let mut x = cell.left() + 7.;
    if photo.flag != 0 {
        flag_icon(painter, palette, Pos2::new(x + 4., y), photo.flag, selected);
        x += 14.;
    }
    // How far right the flag, stars and copy name reach: the editable preview
    // mark is drawn only clear of them.
    let mut reached = x;
    if photo.rating > 0 {
        let stars = painter.text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            "★".repeat(photo.rating as usize),
            FontId::proportional(text::MICRO),
            palette.tone(if selected { Tone::PANEL } else { Tone::SOFT }),
        );
        reached = reached.max(stars.right());
    }
    if photo.master.is_some() {
        let name = if photo.copy_name.is_empty() {
            "Copy"
        } else {
            &photo.copy_name
        };
        let galley = painter.layout_no_wrap(name.into(), FontId::proportional(text::MICRO), ink);
        let space = cell.width() * 0.36;
        let left = cell.center().x - galley.size().x.min(space) / 2.;
        reached = reached.max(left + galley.size().x.min(space));
        painter
            .with_clip_rect(Rect::from_min_size(
                Pos2::new(left, y - 7.),
                Vec2::new(space, 14.),
            ))
            .galley(Pos2::new(left, y - galley.size().y / 2.), galley, ink);
    }
    // Lightroom's Smart Preview mark, filled while the copy is up to date,
    // struck through once it is out of date. Left out of a cell too narrow for
    // it beside the stars and copy name; the cell's tooltip and the Metadata
    // panel still say whether the photo has a copy.
    if let Some(copy) = copy
        && let Some(mark) = copy_mark(cell, y, reached)
    {
        let stroke = egui::Stroke::new(1., ink);
        painter.rect_stroke(mark, 1., stroke, egui::StrokeKind::Inside);
        match copy {
            CopyState::UpToDate => {
                painter.rect_filled(mark.shrink(2.), 0., ink);
            }
            CopyState::OutOfDate => {
                painter.line_segment(
                    [mark.left_bottom(), mark.right_top()],
                    egui::Stroke::new(1., Color32::from_rgb(210, 150, 60)),
                );
            }
        }
    }
    if !available {
        painter.text(
            Pos2::new(cell.right() - 38., y),
            Align2::RIGHT_CENTER,
            "?",
            FontId::proportional(text::SMALL),
            Color32::from_rgb(210, 150, 60),
        );
    }
}
/// Where the editable preview mark goes in a cell's footer at height `y`: a
/// small square left of the offline mark (right-aligned 38 px from the edge),
/// clear of it, of the collection badge (centred 24 px from the edge) and of
/// the Quick Collection marker (10 px). `None` when the flag, stars or copy
/// name, which reach `reached`, leave no room for it.
fn copy_mark(cell: egui::Rect, y: f32, reached: f32) -> Option<egui::Rect> {
    let mark = egui::Rect::from_center_size(
        egui::Pos2::new(cell.right() - 52., y),
        egui::Vec2::splat(8.),
    );
    (mark.left() >= reached + 2.).then_some(mark)
}
/// Lightroom's virtual copy badge: the image's lower left corner folded
/// over. `background` is what shows behind the fold.
pub(in crate::app) fn copy_badge(
    painter: &egui::Painter,
    palette: &theme::Palette,
    image: egui::Rect,
    background: Color32,
) {
    let size = (image.width().min(image.height()) * 0.12).clamp(8., 16.);
    let corner = image.left_bottom();
    let up = corner - Vec2::new(0., size);
    let right = corner + Vec2::new(size, 0.);
    painter.add(egui::Shape::convex_polygon(
        vec![corner, right, up],
        background,
        egui::Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![up, right, corner + Vec2::new(size, -size)],
        palette.tone(Tone::TEXT),
        egui::Stroke::new(1., Color32::from_black_alpha(160)),
    ));
}
/// The stack badge at `corner`: the stack's count on its top, collapsed or
/// not, and each other photo's place in it while expanded. Returns where it
/// is, for a click.
pub(in crate::app) fn stack_badge(
    painter: &egui::Painter,
    palette: &theme::Palette,
    corner: egui::Pos2,
    place: crate::catalog::StackPlace,
) -> egui::Rect {
    let label = if place.is_top() {
        place.count.to_string()
    } else {
        format!("{} of {}", place.index + 1, place.count)
    };
    let galley = painter.layout_no_wrap(
        label,
        egui::FontId::proportional(text::MICRO),
        palette.tone(Tone::STRONG),
    );
    let lines = if place.is_top() { 7. } else { 0. };
    let size = galley.size() + Vec2::new(8. + lines, 2.);
    let badge = egui::Rect::from_min_size(corner + Vec2::splat(3.), size);
    painter.rect_filled(badge, radius::SMALL, Color32::from_black_alpha(170));
    if place.is_top() {
        // Two cards, one behind the other: a stack, collapsed or not.
        let card = egui::Rect::from_min_size(badge.min + Vec2::new(4., 3.5), Vec2::splat(5.));
        let ink = palette.tone(if place.collapsed {
            Tone::STRONG
        } else {
            Tone::SOFT
        });
        painter.rect_stroke(
            card.translate(Vec2::new(1.5, -1.5)),
            0.,
            egui::Stroke::new(1., ink),
            egui::StrokeKind::Inside,
        );
        painter.rect_filled(card, 0., ink);
    }
    painter.galley(
        badge.min + Vec2::new(4. + lines, 1.),
        galley,
        palette.tone(Tone::STRONG),
    );
    badge
}
/// What a card's sync line says about its photo. Every state is the same short
/// line along the card's bottom edge, below its flag and stars, told apart by
/// tone and length: the interface stays neutral beside the photos, so the
/// line never draws the eye from the photo being edited. The lines that stay
/// for as long as Auto Sync is on are grey; the accent, which elsewhere means
/// something is on, marks only a write under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SyncMark {
    /// The open photo, whose edits Auto Sync writes to the linked photos: the
    /// longest line, a lighter grey, in the accent while `writing` to them.
    Source { writing: bool },
    /// A photo Auto Sync would write the open photo's next edit to, and whose
    /// thumbnail shows its edit: a shorter grey line.
    Linked,
    /// A photo whose thumbnail doesn't show its edit yet, because the edit is
    /// still being written or its new preview is on its way: the shorter line
    /// in the accent. Past [`UPDATING_PULSE_AFTER`] it pulses slowly, so a
    /// write that takes a while still reads as under way, and a quick one
    /// doesn't flicker.
    Updating,
}
/// How long a thumbnail stays out of date before its line starts to pulse.
const UPDATING_PULSE_AFTER: f64 = 0.6;
/// One pulse of an updating line, in seconds. Every line pulses on the same
/// clock, so a row of them reads as one sync and not as separate jobs.
const UPDATING_PULSE_PERIOD: f64 = 1.6;
/// Paints `mark` under `card`, the rectangle of photo `id`'s card, filled
/// with `fill`. Called for every card every frame, with None for a card that
/// has no line, so an updating photo's pulse starts again from its delay the
/// next time.
pub(in crate::app) fn sync_mark(
    ui: &egui::Ui,
    palette: &theme::Palette,
    card: egui::Rect,
    fill: Color32,
    id: crate::catalog::PhotoId,
    mark: Option<SyncMark>,
) {
    let since = egui::Id::new(("sync-mark-updating-since", id));
    if mark != Some(SyncMark::Updating) {
        ui.ctx().data_mut(|d| d.remove_temp::<f64>(since));
    }
    let Some(mark) = mark else {
        return;
    };
    // A grey `step` of the way from the card's own towards a contrasting
    // one, darker on a light card and lighter on a dark one: the cards of the
    // grid and the strip, selected or not, range from near black to light
    // grey.
    let [r, g, b, _] = fill.to_array();
    let light = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32 > 100.;
    let grey = |step: f32| {
        if light {
            fill.lerp_to_gamma(palette.tone(Tone::DEEP), step)
        } else {
            fill.lerp_to_gamma(palette.tone(Tone::TEXT), step)
        }
    };
    // The accent is a mid-tone, as dark as a selected card in the strip and
    // darker than one in the grid, so it too is moved away from the card.
    let accent = if light {
        palette
            .accent()
            .lerp_to_gamma(palette.tone(Tone::DEEP), 0.35)
    } else {
        palette
            .accent_hover()
            .lerp_to_gamma(palette.tone(Tone::TEXT), 0.3)
    };
    let (length, color) = match mark {
        SyncMark::Source { writing: true } => (0.6, accent),
        SyncMark::Source { writing: false } => (0.6, grey(0.5)),
        SyncMark::Linked => (0.4, grey(0.3)),
        SyncMark::Updating => {
            let now = ui.input(|i| i.time);
            let since = ui.ctx().data_mut(|d| *d.get_temp_mut_or(since, now));
            let waited = now - since;
            let strength = if waited < UPDATING_PULSE_AFTER {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        UPDATING_PULSE_AFTER - waited,
                    ));
                1.
            } else {
                ui.ctx().request_repaint();
                let phase = now / UPDATING_PULSE_PERIOD * std::f64::consts::TAU;
                // From full strength down to 40% and back, starting at full.
                0.7 + 0.3 * phase.cos() as f32
            };
            (0.4, fill.lerp_to_gamma(accent, strength))
        }
    };
    let line = egui::Rect::from_center_size(
        egui::pos2(card.center().x, card.bottom() - 3.),
        Vec2::new(card.width() * length, 2.),
    );
    ui.painter().rect_filled(line, 1., color);
}
/// Extension filter status badge at a thumbnail's upper-right corner:
/// amber warning badge for missing/incompatible/HDR/failed filters, or a
/// muted info dot for disabled extensions whose kernels still render.
pub(in crate::app) fn filter_badge_paint(
    painter: &egui::Painter,
    palette: &theme::Palette,
    top_right: egui::Pos2,
    notice: &crate::develop::filters::FilterNotice,
) -> egui::Rect {
    let is_info = notice.kind == crate::develop::filters::FilterNoticeKind::DisabledExtension;
    let size = Vec2::splat(16.);
    let badge = egui::Rect::from_min_size(
        egui::Pos2::new(top_right.x - size.x - 3., top_right.y + 3.),
        size,
    );
    let (bg, fg, glyph) = if is_info {
        (
            Color32::from_black_alpha(165),
            palette.tone(Tone::SOFT),
            "i",
        )
    } else {
        (Color32::from_rgb(196, 134, 34), Color32::WHITE, "!")
    };
    painter.rect_filled(badge, radius::SMALL, bg);
    painter.text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(text::MICRO),
        fg,
    );
    badge
}
/// " / Copy 1" for a virtual copy, as Lightroom names it after the file.
pub(in crate::app) use crate::app::formatting::copy_suffix;
/// What a thumbnail's context menu asked for.
pub(in crate::app) enum PhotoAction {
    Develop,
    Reveal,
    CopyPath,
    /// Find on Disk…: pick the file of an offline photo.
    FindOnDisk,
    Edit(crate::app::library::photo_metadata::Edit),
    Copy(super::CopyAction),
    /// Save Metadata to Files.
    SaveMetadata,
    /// Read Metadata from Files.
    ReadMetadata,
    /// Edit Capture Time….
    EditCaptureTime,
    /// Remove from Catalog.
    Remove,
    /// Move to Trash.
    Trash,
    /// Rename Photo… or Rename Photos….
    Rename,
    /// Move to Folder…: the photo's files to another catalog folder.
    MoveToFolder,
    /// Export…, or Export with Previous (`previous`): the photos to files.
    Export {
        previous: bool,
    },
    /// Export as Catalog…: the photos into a new catalog of their own.
    ExportCatalog,
    /// Edit In with the external editor at this place in Preferences' list.
    EditIn(usize),
    /// Edit In › Configure External Editors…: Preferences on that page.
    ConfigureEditors,
    /// Library › Previews: Build Standard-Sized Previews.
    BuildPreviews(crate::catalog::preview_cache::PreviewKind),
    /// Library › Previews: Discard 1:1 Previews, or Standard and 1:1.
    DiscardPreviews(Vec<crate::catalog::preview_cache::PreviewKind>),
    /// Library › Previews: Build Editable Previews.
    BuildEditablePreviews,
    /// Library › Previews: Discard Editable Previews.
    DiscardEditablePreviews,
    /// Develop's Set as Reference Photo.
    SetReference,
    /// Photo Merge › HDR…: the photos, a bracket, into one HDR DNG.
    MergeHdr,
    /// Photo Merge › Panorama…: the photos into one panorama DNG.
    MergePano,
    /// A Photo › Stacking command.
    Stack(super::StackAction),
    /// The stack badge was clicked: that stack collapses or expands.
    StackBadge,
    /// Add to Collection: the photos go into this collection.
    AddToCollection(crate::catalog::CollectionId),
    /// Go to Collection, or the collection badge: show this collection.
    GoToCollection(crate::catalog::CollectionId),
    /// Remove from Collection: the photos come out of the collection shown.
    RemoveFromCollection,
}
/// Export… and Export with Previous's shortcuts, as Develop's menu shows them.
pub(in crate::app) const EXPORT_SHORTCUTS: (&str, &str) = if cfg!(target_os = "macos") {
    ("⇧⌘E", "⌥⇧⌘E")
} else {
    ("Ctrl+Shift+E", "Ctrl+Alt+Shift+E")
};
/// Save Metadata to Files's shortcut, as Lightroom's Cmd+S / Ctrl+S.
pub(in crate::app) const SAVE_METADATA_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘S"
} else {
    "Ctrl+S"
};
/// Edit In's shortcut for the first external editor, as Lightroom's Edit in
/// Photoshop.
pub(in crate::app) const EDIT_IN_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘E"
} else {
    "Ctrl+E"
};
/// Remove from Collection's shortcut: Delete, which does the same in a
/// collection.
const REMOVE_FROM_COLLECTION_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌫"
} else {
    "Backspace"
};
/// Remove from Catalog's shortcut, as Lightroom shows it.
const REMOVE_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌥⌫"
} else {
    "Alt+Backspace"
};
/// Move to Trash's shortcut, as Lightroom shows Remove and Trash Photos'.
const TRASH_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘⌥⇧⌫"
} else {
    "Ctrl+Alt+Shift+Backspace"
};
/// Create Virtual Copy's shortcut, as Lightroom shows it.
pub(in crate::app) const VIRTUAL_COPY_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘'"
} else {
    "Ctrl+'"
};
/// Group into Stack's and Unstack's shortcuts, as Lightroom shows them.
const GROUP_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘G"
} else {
    "Ctrl+G"
};
const UNSTACK_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⇧⌘G"
} else {
    "Ctrl+Shift+G"
};
/// Photo › Stacking, for `photo`; the choice made.
fn stacking_menu(
    ui: &mut egui::Ui,
    photo: &Photo,
    module: super::Module,
) -> Option<super::StackAction> {
    use super::StackAction as A;
    use crate::app::ui::widgets::{menu_item, menu_separator};
    let stacked = photo.stack.is_some();
    let (top, last) = photo
        .stack
        .map_or((false, false), |s| (s.is_top(), s.index + 1 == s.count));
    let library = module == super::Module::Library;
    let toggle = if photo.stack.is_some_and(|s| s.collapsed) {
        "Expand Stack"
    } else {
        "Collapse Stack"
    };
    let items = [
        Some(("Group into Stack", GROUP_SHORTCUT, true, A::Group)),
        Some(("Unstack", UNSTACK_SHORTCUT, stacked, A::Unstack)),
        Some(("Remove from Stack", "", stacked, A::Remove)),
        None,
        Some(("Move to Top of Stack", "⇧S", stacked && !top, A::MoveToTop)),
        Some(("Move Up in Stack", "", stacked && !top, A::MoveUp)),
        Some(("Move Down in Stack", "", stacked && !last, A::MoveDown)),
        None,
        Some((toggle, "S", stacked, A::Toggle)),
        Some(("Collapse All Stacks", "", true, A::CollapseAll)),
        Some(("Expand All Stacks", "", true, A::ExpandAll)),
        None,
        Some(("Auto-Stack by Capture Time…", "", library, A::AutoStack)),
    ];
    let mut choice = None;
    for item in items {
        match item {
            None => menu_separator(ui),
            Some((title, shortcut, enabled, action)) => {
                if menu_item(ui, title, shortcut, enabled, false) {
                    choice = Some(action);
                }
            }
        }
    }
    choice
}
/// What a photo's menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum MenuTarget {
    /// The photo alone.
    Photo,
    /// The photo alone, though it is one of several selected: as in
    /// Lightroom's Develop filmstrip, Photo Merge still takes them all.
    PhotoInSelection,
    /// Every selected photo, the photo one of them.
    Selection,
}
impl MenuTarget {
    /// Whether its entries act on the photo alone.
    pub(in crate::app) fn single(self) -> bool {
        self != Self::Selection
    }
    /// Whether Photo Merge is offered: a bracket is more than one photo,
    /// the selection's.
    pub(in crate::app) fn merges(self) -> bool {
        self != Self::Photo
    }
}
/// Whether Find on Disk… is offered: for one photo, offline.
pub(in crate::app) fn find_on_disk_enabled(available: bool, single: bool) -> bool {
    !available && single
}
/// Add to Collection's submenu: each set a submenu of its own, each
/// collection an item. Returns the collection chosen.
fn collection_menu(
    ui: &mut egui::Ui,
    nodes: &[super::collections::CollectionNode],
) -> Option<crate::catalog::CollectionId> {
    use crate::app::ui::widgets::{menu_item, submenu};
    crate::app::ui::widgets::menu_width(ui, 210.);
    ui.spacing_mut().item_spacing.y = 0.;
    let mut chosen = None;
    for node in nodes {
        if node.set {
            submenu(ui, &node.name, !node.children.is_empty(), |ui| {
                if let Some(id) = collection_menu(ui, &node.children) {
                    chosen = Some(id);
                }
            });
        } else if node.smart.is_none() && menu_item(ui, &node.name, "", true, false) {
            // Smart collections take no photos by hand.
            chosen = Some(node.id);
        }
    }
    chosen
}
/// What the thumbnail menu offers of collections, and of external editors.
#[derive(Clone, Copy, Default)]
pub(in crate::app) struct MenuCollections<'a> {
    /// The Collections panel's tree, for Add to Collection.
    pub tree: &'a [super::collections::CollectionNode],
    /// The photo's collections, for Go to Collection.
    pub photo: &'a [(crate::catalog::CollectionId, String)],
    /// The label of Remove from Collection, offered only when the source
    /// shown is a collection photos can be taken out of: see
    /// [`super::LibraryCore::collection_removal`].
    pub remove_from: Option<&'static str>,
    /// The external editors' names, for Edit In.
    pub editors: &'a [String],
}
/// The Edit In submenu of a photo menu, offered when `enabled`: what was
/// chosen from [`edit_in_menu`], the menu closed then.
pub(in crate::app) fn edit_in_submenu(
    ui: &mut egui::Ui,
    enabled: bool,
    editors: &[String],
) -> Option<PhotoAction> {
    crate::app::ui::widgets::submenu(ui, "Edit In", enabled, |ui| {
        let chosen = edit_in_menu(ui, editors);
        if chosen.is_some() {
            ui.close();
        }
        chosen
    })
    .flatten()
}
/// Edit In's entries: each external editor, the first with its shortcut,
/// then Configure External Editors….
fn edit_in_menu(ui: &mut egui::Ui, editors: &[String]) -> Option<PhotoAction> {
    use crate::app::ui::widgets::{menu_item, menu_separator};
    crate::app::ui::widgets::menu_width(ui, 230.);
    ui.spacing_mut().item_spacing.y = 0.;
    let mut action = None;
    for (i, name) in editors.iter().enumerate() {
        let shortcut = if i == 0 { EDIT_IN_SHORTCUT } else { "" };
        if menu_item(ui, &format!("Edit in {name}"), shortcut, true, false) {
            action = Some(PhotoAction::EditIn(i));
        }
    }
    if !editors.is_empty() {
        menu_separator(ui);
    }
    if menu_item(ui, "Configure External Editors…", "", true, false) {
        action = Some(PhotoAction::ConfigureEditors);
    }
    action
}
/// Go to Collection's list: the photo's collections, by name.
fn go_to_menu(
    ui: &mut egui::Ui,
    collections: &[(crate::catalog::CollectionId, String)],
) -> Option<crate::catalog::CollectionId> {
    use crate::app::ui::widgets::menu_item;
    crate::app::ui::widgets::menu_width(ui, 210.);
    ui.spacing_mut().item_spacing.y = 0.;
    let mut chosen = None;
    for (id, name) in collections {
        if menu_item(ui, name, "", true, false) {
            chosen = Some(*id);
        }
    }
    chosen
}
/// Whether a photo's file is `available`, and whether it has an up-to-date
/// editable preview recorded (`copy`), which Develop opens it from while it
/// isn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Presence {
    pub available: bool,
    pub copy: bool,
}
/// The right-click menu shared by grid cells and the Develop filmstrip.
/// Open in Develop is greyed out for a photo Develop cannot open, e.g. one
/// not `available` without a `copy`, with the reason in place of its shortcut.
/// In Develop's filmstrip it starts with Set as Reference Photo, as in
/// Lightroom. Find on Disk… is offered for a photo not `available` when the
/// menu acts on it alone (`target`). Stacking is offered where the source
/// shows stacks (`stacks`), or for a photo in none. Photo Merge › HDR… takes
/// a selection, never a photo alone. Edit In lists the external `editors`,
/// as Lightroom's menu starts with it.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn photo_menu(
    response: &egui::Response,
    photo: &Photo,
    presence: Presence,
    target: MenuTarget,
    module: super::Module,
    stacks: bool,
    collections: MenuCollections<'_>,
    mut probe_refusal: impl FnMut(bool) -> Option<super::Refusal>,
) -> Option<PhotoAction> {
    let MenuCollections {
        tree: collections,
        photo: in_collections,
        remove_from,
        editors,
    } = collections;
    use crate::app::library::photo_metadata::{Edit, LABELS};
    use crate::app::ui::widgets::{menu_item, menu_separator, submenu};
    let Presence { available, copy } = presence;
    let mut action = None;
    // Start/refresh the off-UI-thread refusal probe as soon as the menu opens.
    if crate::app::ui::widgets::context_clicked(response) {
        let _ = probe_refusal(true);
    }
    crate::app::ui::widgets::context_menu(response, |ui| {
        crate::app::ui::widgets::menu_width(ui, 210.);
        ui.spacing_mut().item_spacing.y = 0.;
        let refusal = probe_refusal(false);
        if module == super::Module::Develop {
            if menu_item(ui, "Set as Reference Photo", "", refusal.is_none(), false) {
                action = Some(PhotoAction::SetReference);
                ui.close();
            }
            menu_separator(ui);
        }
        if let Some(chosen) = edit_in_submenu(ui, true, editors) {
            action = Some(chosen);
        }
        menu_separator(ui);
        // Offline with an up-to-date copy recorded, it opens from that; opening
        // checks the copy and says why, if it can't.
        let open_refusal = refusal.filter(|r| !(*r == super::Refusal::Offline && copy));
        let shortcut = open_refusal
            .as_ref()
            .map_or("D".into(), super::Refusal::label);
        if menu_item(
            ui,
            "Open in Develop",
            &shortcut,
            open_refusal.is_none(),
            false,
        ) {
            action = Some(PhotoAction::Develop);
            ui.close();
        }
        if menu_item(ui, crate::platform::reveal::LABEL, "", true, false) {
            action = Some(PhotoAction::Reveal);
            ui.close();
        }
        if menu_item(ui, "Copy File Path", "", true, false) {
            action = Some(PhotoAction::CopyPath);
            ui.close();
        }
        if menu_item(
            ui,
            "Find on Disk…",
            "",
            find_on_disk_enabled(available, target.single()),
            false,
        ) {
            action = Some(PhotoAction::FindOnDisk);
            ui.close();
        }
        menu_separator(ui);
        use super::CopyAction;
        let copy = photo.master.is_some();
        for (title, shortcut, enabled, choice) in [
            (
                "Create Virtual Copy",
                VIRTUAL_COPY_SHORTCUT,
                true,
                CopyAction::Create(photo.id),
            ),
            (
                "Set Copy as Master",
                "",
                copy,
                CopyAction::SetMaster(photo.id),
            ),
            (
                "Remove Virtual Copy…",
                "",
                copy,
                CopyAction::Remove(photo.id),
            ),
        ] {
            if menu_item(ui, title, shortcut, enabled, false) {
                action = Some(PhotoAction::Copy(choice));
                ui.close();
            }
        }
        menu_separator(ui);
        submenu(ui, "Photo Merge", target.merges(), |ui| {
            crate::app::ui::widgets::menu_width(ui, 120.);
            ui.spacing_mut().item_spacing.y = 0.;
            if menu_item(ui, "HDR…", "", true, false) {
                action = Some(PhotoAction::MergeHdr);
                ui.close();
            }
            if menu_item(ui, "Panorama…", "", true, false) {
                action = Some(PhotoAction::MergePano);
                ui.close();
            }
        });
        menu_separator(ui);
        submenu(ui, "Stacking", stacks, |ui| {
            crate::app::ui::widgets::menu_width(ui, 250.);
            ui.spacing_mut().item_spacing.y = 0.;
            if let Some(choice) = stacking_menu(ui, photo, module) {
                action = Some(PhotoAction::Stack(choice));
                ui.close();
            }
        });
        menu_separator(ui);
        submenu(ui, "Add to Collection", !collections.is_empty(), |ui| {
            if let Some(id) = collection_menu(ui, collections) {
                action = Some(PhotoAction::AddToCollection(id));
                ui.close();
            }
        });
        submenu(ui, "Go to Collection", !in_collections.is_empty(), |ui| {
            if let Some(id) = go_to_menu(ui, in_collections) {
                action = Some(PhotoAction::GoToCollection(id));
                ui.close();
            }
        });
        if let Some(label) = remove_from
            && menu_item(ui, label, REMOVE_FROM_COLLECTION_SHORTCUT, true, false)
        {
            action = Some(PhotoAction::RemoveFromCollection);
            ui.close();
        }
        menu_separator(ui);
        if menu_item(
            ui,
            "Save Metadata to Files",
            SAVE_METADATA_SHORTCUT,
            true,
            false,
        ) {
            action = Some(PhotoAction::SaveMetadata);
            ui.close();
        }
        if menu_item(ui, "Read Metadata from Files…", "", true, false) {
            action = Some(PhotoAction::ReadMetadata);
            ui.close();
        }
        // Its window is the Library's.
        if menu_item(
            ui,
            "Edit Capture Time…",
            "",
            module == super::Module::Library,
            false,
        ) {
            action = Some(PhotoAction::EditCaptureTime);
            ui.close();
        }
        if menu_item(ui, "Rename…", "F2", true, false) {
            action = Some(PhotoAction::Rename);
            ui.close();
        }
        if menu_item(ui, "Move to Folder…", "", true, false) {
            action = Some(PhotoAction::MoveToFolder);
            ui.close();
        }
        menu_separator(ui);
        let (export, previous) = EXPORT_SHORTCUTS;
        if menu_item(ui, "Export…", export, true, false) {
            action = Some(PhotoAction::Export { previous: false });
            ui.close();
        }
        if menu_item(ui, "Export with Previous", previous, true, false) {
            action = Some(PhotoAction::Export { previous: true });
            ui.close();
        }
        if menu_item(ui, "Export as Catalog…", "", true, false) {
            action = Some(PhotoAction::ExportCatalog);
            ui.close();
        }
        menu_separator(ui);
        if menu_item(ui, "Remove from Catalog…", REMOVE_SHORTCUT, true, false) {
            action = Some(PhotoAction::Remove);
            ui.close();
        }
        if menu_item(ui, "Move to Trash…", TRASH_SHORTCUT, true, false) {
            action = Some(PhotoAction::Trash);
            ui.close();
        }
        menu_separator(ui);
        submenu(ui, "Previews", true, |ui| {
            crate::app::ui::widgets::menu_width(ui, 250.);
            ui.spacing_mut().item_spacing.y = 0.;
            use crate::catalog::preview_cache::PreviewKind;
            if menu_item(ui, "Build Standard-Sized Previews", "", true, false) {
                action = Some(PhotoAction::BuildPreviews(PreviewKind::Standard));
                ui.close();
            }
            if menu_item(ui, "Build 1:1 Previews", "", true, false) {
                action = Some(PhotoAction::BuildPreviews(PreviewKind::OneToOne));
                ui.close();
            }
            menu_separator(ui);
            if menu_item(ui, "Discard 1:1 Previews", "", true, false) {
                action = Some(PhotoAction::DiscardPreviews(vec![PreviewKind::OneToOne]));
                ui.close();
            }
            if menu_item(ui, "Discard Standard and 1:1 Previews", "", true, false) {
                action = Some(PhotoAction::DiscardPreviews(PreviewKind::ALL.to_vec()));
                ui.close();
            }
            menu_separator(ui);
            if menu_item(ui, "Build Editable Previews", "", true, false) {
                action = Some(PhotoAction::BuildEditablePreviews);
                ui.close();
            }
            if menu_item(ui, "Discard Editable Previews", "", true, false) {
                action = Some(PhotoAction::DiscardEditablePreviews);
                ui.close();
            }
        });
        menu_separator(ui);
        submenu(ui, "Set Flag", true, |ui| {
            crate::app::ui::widgets::menu_width(ui, 170.);
            ui.spacing_mut().item_spacing.y = 0.;
            for (flag, title) in [(1, "Flagged"), (0, "Unflagged"), (-1, "Rejected")] {
                if menu_item(
                    ui,
                    title,
                    ["X", "U", "P"][(flag + 1) as usize],
                    true,
                    photo.flag == flag,
                ) {
                    action = Some(PhotoAction::Edit(Edit::Flag(flag)));
                    ui.close();
                }
            }
        });
        submenu(ui, "Set Rating", true, |ui| {
            crate::app::ui::widgets::menu_width(ui, 170.);
            ui.spacing_mut().item_spacing.y = 0.;
            for rating in 0..=5 {
                let title = if rating == 0 {
                    "None".into()
                } else {
                    "★".repeat(rating as usize)
                };
                if menu_item(
                    ui,
                    &title,
                    &rating.to_string(),
                    true,
                    photo.rating == rating,
                ) {
                    action = Some(PhotoAction::Edit(Edit::Rating(rating)));
                    ui.close();
                }
            }
        });
        submenu(ui, "Set Color Label", true, |ui| {
            let palette = theme::palette(ui.ctx());
            crate::app::ui::widgets::menu_width(ui, 170.);
            ui.spacing_mut().item_spacing.y = 0.;
            for (label, key) in LABELS
                .into_iter()
                .zip(["6", "7", "8", "9", ""])
                .chain([("", "")])
            {
                let title = if label.is_empty() { "None" } else { label };
                let before = ui.cursor().min;
                if menu_item(ui, title, key, true, photo.label == label) {
                    action = Some(PhotoAction::Edit(Edit::Label(label.into())));
                    ui.close();
                }
                if let Some(color) =
                    crate::app::library::photo_metadata::label_color(&palette, label)
                {
                    let chip = egui::Rect::from_center_size(
                        before + Vec2::new(ui.available_width() - 60., 12.),
                        Vec2::splat(9.),
                    );
                    ui.painter().rect_filled(chip, radius::SMALL, color);
                }
            }
        });
    });
    action
}

#[cfg(test)]
#[path = "cell_menu_tests.rs"]
mod menu_tests;

#[cfg(test)]
mod footer_tests {
    use super::copy_mark;
    use eframe::egui::{Pos2, Rect, Vec2};

    /// At the grid's narrowest cell, 80 px, a flagged photo's five stars reach
    /// x = 72.8 (measured with the app's fonts on macOS): the editable preview
    /// mark is left out rather than drawn over them, and drawn clear of them in a
    /// cell wide enough.
    #[test]
    fn the_editable_preview_mark_never_overlaps_the_stars() {
        let narrow = Rect::from_min_size(Pos2::ZERO, Vec2::new(80., 100.));
        assert_eq!(copy_mark(narrow, 90., 72.8), None);
        let wide = Rect::from_min_size(Pos2::ZERO, Vec2::new(160., 120.));
        let mark = copy_mark(wide, 110., 72.8).expect("room for it");
        assert!(mark.left() >= 72.8 + 2.);
        // Clear of the offline mark, right-aligned 38 px from the edge and about
        // 7 px wide, and so of the collection badge (14 px, centred 24 px from
        // the edge) and the Quick Collection marker (10 px) beyond it.
        assert!(mark.right() < wide.right() - 38. - 7.);
        // Nothing to its left: drawn even in the narrowest cell.
        assert!(copy_mark(narrow, 90., narrow.left() + 7.).is_some());
    }
}
