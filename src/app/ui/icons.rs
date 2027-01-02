//! The interface's icons: Lucide outlines (fastframe-icons), drawn in white
//! and tinted where they are painted. RAWmakase's own copies live in
//! `assets/icons`; the rest come from fastframe's shared set.
use eframe::egui::{self, Color32, Rect};

fastframe_icons::icons! {
    /// Every icon the interface draws.
    pub(in crate::app) enum Icon {
        prefix: "rawmakase-icon-",
        directory: "../../../assets/icons/",
        Undo => "undo-2",
        Redo => "redo-2",
        BeforeAfter => "columns-2",
        Before => "before-after-yy",
        Import => "download",
        Export => "upload",
        Reset => "rotate-ccw",
        Eyedropper => "pipette",
        Crop => "crop",
        Camera => "camera",
        Flag => "flag",
        Rejected => "flag-off",
        Folder => "folder",
        FolderPlus => "folder-plus",
        PanelLeftOpen => "panel-left-open",
        PanelRight => "panel-right",
        PanelRightOpen => "panel-right-open",
        PanelBottom => "panel-bottom",
        PanelBottomOpen => "panel-bottom-open",
        Collection => "images",
        CollectionSet => "box",
        SmartCollection => "list-filter",
        Keyboard => "keyboard",
        Bug => "bug",
        GridView => "layout-grid",
        ListView => "list",
        LoupeView => "square",
        BeforeAlone => "panel-single",
        SideBySideLeftRight => "panels-left-right",
        SideBySideTopBottom => "panels-top-bottom",
        SplitLeftRight => "square-split-horizontal",
        SplitTopBottom => "square-split-vertical",
        SurveyView => "layout-dashboard",
        Presets => "layers",
        Looks => "film",
        Bandage => "bandage",
        Brush => "brush",
        Palette => "palette",
        Sun => "sun",
        Depth => "mountain",
        MaskTool => "circle-dot-dashed",
        History => "history",
        Edit => "sliders-horizontal",
        ColorWheels => "color-wheels",
        DetailTriangle => "triangle",
        Aperture => "aperture",
        Vignette => "vignette",
        RotateLeft => "rotate-ccw-square",
        RotateRight => "rotate-cw-square",
        FlipHorizontal => "flip-horizontal-2",
        FlipVertical => "flip-vertical-2",
        SwapOrientation => "arrow-left-right",
        AspectLocked => lucide "lock",
        AspectUnlocked => "lock-open",
        FocusLinked => lucide "lock",
        FocusUnlinked => "lock-open",
        Settings => lucide "settings",
        Catalog => "library-big",
        Performance => "gauge",
        Extensions => "puzzle",
        ExternalEditing => "external-link",
        Monitor => lucide "monitor",
        Close => lucide "x",
        Check => lucide "check",
        Add => lucide "plus",
        More => lucide "ellipsis",
        ChevronDown => lucide "chevron-down",
        ChevronUp => lucide "chevron-up",
        ChevronRight => lucide "chevron-right",
        ChevronLeft => lucide "chevron-left",
        PanelLeft => lucide "panel-left",
        Eye => lucide "eye",
        Search => lucide "search",
        People => lucide "users",
        Person => lucide "user",
        EyeOff => lucide "eye-off",
        Copy => lucide "copy",
        Paste => "clipboard-paste",
        Sync => lucide "refresh-cw",
        Crosshair => "crosshair",
        /// In place of something that can't be shown, such as an extension's
        /// broken icon.
        Failed => lucide "circle-alert",
    }
}

/// Registers the icons with egui, after its SVG loader.
pub(in crate::app) fn install(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
    fastframe_icons::install::<Icon>(ctx);
}

/// Paints `icon` into `rect`, tinted. Nothing is drawn until the SVG is
/// rasterized, which happens on first use at each size.
pub(in crate::app) fn paint(painter: &egui::Painter, icon: Icon, rect: Rect, tint: Color32) {
    paint_uri(painter, icon.uri(), rect, tint);
}

/// Paints the white outline loaded at `uri` (an extension's icon) as
/// [`paint`] paints the app's own.
pub(in crate::app) fn paint_uri(painter: &egui::Painter, uri: &str, rect: Rect, tint: Color32) {
    let ctx = painter.ctx();
    let ppp = ctx.pixels_per_point();
    let rect = pixel_aligned(rect, ppp);
    let hint = egui::SizeHint::Height((rect.height() * ppp).round() as u32);
    if let Ok(egui::load::TexturePoll::Ready { texture }) =
        ctx.try_load_texture(uri, egui::TextureOptions::LINEAR, hint)
    {
        let uv = Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.));
        painter.image(texture.id, rect, uv, tint);
    }
}

/// Paints `icon` `size` points square, centred on `center`.
pub(in crate::app) fn paint_at(
    painter: &egui::Painter,
    icon: Icon,
    center: egui::Pos2,
    size: f32,
    tint: Color32,
) {
    paint(
        painter,
        icon,
        Rect::from_center_size(center, egui::Vec2::splat(size)),
        tint,
    );
}

/// Whether the image at `uri` can't be drawn `size` points square: the loader
/// failed on it. False while it is still loading.
pub(in crate::app) fn broken(ctx: &egui::Context, uri: &str, size: f32) -> bool {
    let ppp = ctx.pixels_per_point();
    let hint = egui::SizeHint::Height((size * ppp).round().max(1.) as u32);
    ctx.try_load_texture(uri, egui::TextureOptions::LINEAR, hint)
        .is_err()
}

/// Paints the outline at `uri` `size` points square, centred on `center`.
pub(in crate::app) fn paint_uri_at(
    painter: &egui::Painter,
    uri: &str,
    center: egui::Pos2,
    size: f32,
    tint: Color32,
) {
    paint_uri(
        painter,
        uri,
        Rect::from_center_size(center, egui::Vec2::splat(size)),
        tint,
    );
}

/// `rect` moved and sized to whole physical pixels, about the same centre.
/// The icon is rasterized at exactly that many pixels; drawn off the pixel
/// grid, linear filtering would blend each of them with its neighbour and
/// blur the outline.
fn pixel_aligned(rect: Rect, pixels_per_point: f32) -> Rect {
    let side = (rect.size() * pixels_per_point)
        .round()
        .max(egui::Vec2::splat(1.));
    let min = (rect.center().to_vec2() * pixels_per_point - side / 2.).round();
    Rect::from_min_size(min.to_pos2(), side) / pixels_per_point
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_pixel_grid(rect: Rect, pixels_per_point: f32) -> bool {
        let physical =
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|v| v * pixels_per_point);
        physical.iter().all(|v| (v - v.round()).abs() < 1e-3)
    }

    #[test]
    fn an_odd_sized_icon_on_a_whole_point_lands_on_whole_pixels() {
        // A 15 pt icon centred on a button: its edges fall on half pixels.
        let rect = Rect::from_center_size(egui::pos2(100., 40.), egui::Vec2::splat(15.));
        assert!(!on_pixel_grid(rect, 1.));
        let aligned = pixel_aligned(rect, 1.);
        assert!(on_pixel_grid(aligned, 1.));
        assert_eq!(aligned.size(), egui::Vec2::splat(15.));
        let shift = aligned.center() - rect.center();
        assert!(shift.x.abs() <= 0.5 && shift.y.abs() <= 0.5);
    }

    #[test]
    fn an_even_sized_icon_on_a_half_point_lands_on_whole_pixels() {
        let rect = Rect::from_center_size(egui::pos2(100.5, 40.5), egui::Vec2::splat(16.));
        let aligned = pixel_aligned(rect, 1.);
        assert!(on_pixel_grid(aligned, 1.));
        assert_eq!(aligned.size(), egui::Vec2::splat(16.));
    }

    #[test]
    fn icons_land_on_whole_pixels_at_fractional_scales() {
        for ppp in [1.25, 1.5, 1.75, 2.] {
            for size in [11., 12., 13., 15., 16.] {
                let rect = Rect::from_center_size(egui::pos2(73.3, 18.7), egui::Vec2::splat(size));
                let aligned = pixel_aligned(rect, ppp);
                assert!(on_pixel_grid(aligned, ppp), "{size} pt at {ppp}x");
                let pixels = aligned.height() * ppp;
                assert!(
                    (pixels - (size * ppp).round()).abs() < 1e-3,
                    "{size} pt at {ppp}x"
                );
            }
        }
    }
}
