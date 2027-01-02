//! Native macOS menu transport (AppKit `NSMenu`). Plain menu action and
//! key-equivalent data live in [`crate::platform::menu`].
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{clear, install, set_key_equivalents, set_recent, take_actions, update};

use crate::platform::menu::Action;

/// A menu item: what it runs and its label.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    allow(dead_code, reason = "the macOS menu's alone")
)]
pub(crate) type Entry = (Action, &'static str);

/// A key map command's item.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    allow(dead_code, reason = "the macOS menu's alone")
)]
const fn command(id: &'static str, label: &'static str) -> Entry {
    (Action::Command(id), label)
}

/// The menus' entries, or a submenu's when it has a title, as Photo's
/// Stacking; a menu or submenu named again is the one made before. Named as Lightroom
/// Classic names them.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    allow(dead_code, reason = "the macOS menu's alone")
)]
pub(crate) const MENUS: &[(&str, Option<&str>, &[Entry])] = &[
    (
        "File",
        None,
        &[
            (Action::NewCatalog, "New Catalog…"),
            (Action::OpenCatalog, "Open Catalog…"),
        ],
    ),
    (
        "File",
        Some("Open Recent"),
        // The catalogs' names are set as the list changes.
        &[
            (Action::OpenRecent(0), ""),
            (Action::OpenRecent(1), ""),
            (Action::OpenRecent(2), ""),
            (Action::OpenRecent(3), ""),
            (Action::OpenRecent(4), ""),
            (Action::OpenRecent(5), ""),
            (Action::OpenRecent(6), ""),
            (Action::OpenRecent(7), ""),
            (Action::OpenRecent(8), ""),
            (Action::OpenRecent(9), ""),
            (Action::ClearRecent, "Clear Menu"),
        ],
    ),
    (
        "File",
        None,
        &[
            (Action::AddFolder, "Add Folder…"),
            (Action::ImportPhotos, "Import Photos…"),
            (Action::FindMissingPhotos, "Find Missing Photos"),
            (Action::Export, "Export…"),
            (Action::Close, "Close Window"),
        ],
    ),
    (
        "Edit",
        None,
        &[
            (Action::Undo, "Undo"),
            (Action::Redo, "Redo"),
            (Action::Cut, "Cut"),
            (Action::Copy, "Copy"),
            (Action::Paste, "Paste"),
            (Action::SelectAll, "Select All"),
            command("select_none", "Select None"),
            command("deselect_active", "Deselect Active Photo"),
            command("select_flagged", "Select Flagged Photos"),
        ],
    ),
    (
        "Photo",
        None,
        &[
            command("loupe", "Open in Loupe"),
            (Action::EditIn, "Edit in External Editor"),
        ],
    ),
    (
        "Photo",
        Some("Photo Merge"),
        &[(Action::MergeHdr, "HDR…"), (Action::MergePano, "Panorama…")],
    ),
    (
        "Photo",
        Some("Stacking"),
        &[
            command("stack:group", "Group into Stack"),
            command("stack:unstack", "Unstack"),
            command("stack:toggle", "Collapse / Expand Stack"),
            command("stack:to_top", "Move to Top of Stack"),
            (Action::AutoStack, "Auto-Stack by Capture Time…"),
        ],
    ),
    (
        "Photo",
        None,
        &[
            command("virtual_copy", "Create Virtual Copy"),
            command("rotate_left", "Rotate Left (CCW)"),
            command("rotate_right", "Rotate Right (CW)"),
        ],
    ),
    (
        "Photo",
        Some("Set Flag"),
        &[
            command("pick", "Flagged"),
            command("unflag", "Unflagged"),
            command("reject", "Rejected"),
            command("toggle_pick", "Toggle Flagged Status"),
            command("flag:raise", "Increase Flag Status"),
            command("flag:lower", "Decrease Flag Status"),
        ],
    ),
    (
        "Photo",
        Some("Set Rating"),
        &[
            command("rating:0", "None"),
            command("rating:1", "★"),
            command("rating:2", "★★"),
            command("rating:3", "★★★"),
            command("rating:4", "★★★★"),
            command("rating:5", "★★★★★"),
            command("rating:lower", "Decrease Rating"),
            command("rating:raise", "Increase Rating"),
        ],
    ),
    (
        "Photo",
        Some("Set Color Label"),
        &[
            command("label:red", "Red"),
            command("label:yellow", "Yellow"),
            command("label:green", "Green"),
            command("label:blue", "Blue"),
            command("label:purple", "Purple"),
            command("label:none", "None"),
        ],
    ),
    (
        "Photo",
        Some("Develop Settings"),
        &[
            command("auto_tone", "Auto Settings"),
            command("auto_white_balance", "Auto White Balance"),
            command("reset", "Reset All Settings"),
            command("copy", "Copy Settings…"),
            command("paste", "Paste Settings"),
            command("paste_previous", "Paste Settings from Previous"),
            command("sync", "Sync Settings…"),
            command("match_exposures", "Match Total Exposures"),
            (Action::ApplyAspectMarker, "Apply Camera Aspect Marker"),
            command("toggle:bw", "Convert to Black & White"),
        ],
    ),
    (
        "Photo",
        None,
        &[
            command("delete", "Delete Photos…"),
            command("remove_from_catalog", "Remove Photos from Catalog"),
            command("delete_rejected", "Delete Rejected Photos…"),
        ],
    ),
    (
        "Develop",
        None,
        &[
            command("new_snapshot", "New Snapshot…"),
            command("new_preset", "New Preset…"),
            command("auto_sync", "Enable Auto Sync"),
            command("reset_crop", "Reset Crop"),
        ],
    ),
    (
        "Develop",
        Some("Set Before"),
        &[
            command(
                "before_after:copy_to_before",
                "Copy After's Settings to Before",
            ),
            command(
                "before_after:copy_to_after",
                "Copy Before's Settings to After",
            ),
            command("before_after:swap", "Swap Before and After Settings"),
        ],
    ),
    (
        "Tools",
        None,
        &[
            command("crop", "Crop"),
            command("remove", "Spot Removal"),
            command("white_balance", "White Balance Selector"),
            command("mask", "Masking"),
        ],
    ),
    (
        "Tools",
        Some("Create New Mask"),
        &[
            command("mask:new_subject", "Select Subject"),
            command("mask:new_sky", "Select Sky"),
            command("mask:new_background", "Select Background"),
            command("mask:new_object", "Objects"),
            command("mask:new_brush", "Brush"),
            command("mask:new_linear", "Linear Gradient"),
            command("mask:new_radial", "Radial Gradient"),
            command("mask:new_color_range", "Color Range"),
            command("mask:new_luminance_range", "Luminance Range"),
            command("mask:new_entire_image", "Entire Image"),
        ],
    ),
    (
        "Tools",
        Some("Targeted Adjustment"),
        &[
            command("targeted:tone_curve", "Tone Curve"),
            command("targeted:hue", "Hue"),
            command("targeted:saturation", "Saturation"),
            command("targeted:luminance", "Luminance"),
            command("targeted:black_white", "Black & White Mix"),
        ],
    ),
    (
        "Tools",
        None,
        &[command("guided_upright", "Guided Upright")],
    ),
    (
        "View",
        None,
        &[
            (Action::Library, "Library"),
            (Action::Develop, "Develop"),
            command("close_view", "Grid"),
            command("library:compare", "Compare"),
            command("library:survey", "Survey"),
            command("zoom", "Toggle Zoom View"),
            command("zoom:in", "Zoom In"),
            command("zoom:out", "Zoom Out"),
            command("fit", "Zoom to Fit"),
            command("zoom:100", "Zoom to 100%"),
            command("magnifier", "Magnifier"),
        ],
    ),
    (
        "View",
        Some("Before/After"),
        &[
            command("before_after:left_right", "Left/Right"),
            command("before_after:split", "Left/Right Split"),
            command("before_after:top_bottom", "Top/Bottom"),
            command("compare", "Before Only"),
            (Action::BeforeMatchLensProfile, "Match Lens Profile"),
        ],
    ),
    (
        "View",
        None,
        &[
            command("reference_view", "Reference View"),
            command("camera_thumbnail", "Camera Thumbnail"),
            command("clipping", "Show Clipping"),
        ],
    ),
    (
        "View",
        Some("Loupe Info"),
        &[command("info", "Cycle Info Display")],
    ),
    (
        "View",
        Some("Grid View Style"),
        &[command("grid:cell_style", "Cycle View Style")],
    ),
    (
        "View",
        Some("Edit Panels"),
        &[
            command("develop:category:basic", "Basic"),
            command("develop:category:color", "Color"),
            command("develop:category:detail", "Detail"),
            command("develop:category:optics", "Optics"),
            command("develop:category:effects", "Effects"),
            command("develop:category:prev", "Previous Category"),
            command("develop:category:next", "Next Category"),
            command("develop:presets", "Presets"),
            command("develop:looks", "Looks"),
            command("develop:history", "History"),
        ],
    ),
    (
        "View",
        None,
        &[
            (Action::Sidebar, "Show Sidebar"),
            (Action::Inspector, "Show Inspector"),
            (Action::Filmstrip, "Show Filmstrip"),
            command("panels:sides", "Toggle Side Panels"),
            command("panels:all", "Toggle All Panels"),
            (Action::Histogram, "Show Histogram"),
            (Action::Vectorscope, "Show Vectorscope"),
            (Action::LightsOut, "Lights Out"),
            command("chrome", "Hide All but the Photo"),
            (Action::Fullscreen, "Enter Full Screen"),
        ],
    ),
    (
        "Help",
        None,
        &[
            (Action::Shortcuts, "Keyboard Shortcuts"),
            (Action::ReportIssue, "Report an Issue…"),
        ],
    ),
];

/// Whether a separator goes before `action`'s item.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "the macOS menu's alone")
)]
pub(crate) fn separated(action: Action) -> bool {
    matches!(
        action,
        Action::Cut
            | Action::ClearRecent
            | Action::Sidebar
            | Action::Fullscreen
            | Action::Export
            | Action::Close
            | Action::AutoStack
            | Action::BeforeMatchLensProfile
            | Action::Command(
                "select_none"
                    | "close_view"
                    | "zoom"
                    | "virtual_copy"
                    | "rotate_left"
                    | "flag:raise"
                    | "rating:lower"
                    | "reset"
                    | "copy"
                    | "toggle:bw"
                    | "delete"
                    | "auto_sync"
                    | "reset_crop"
                    | "mask:new_brush"
                    | "guided_upright"
                    | "develop:category:prev"
                    | "develop:presets"
            )
    )
}

/// The key map commands the menus run.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    allow(dead_code, reason = "the macOS menu's alone")
)]
pub(crate) fn commands() -> impl Iterator<Item = Action> {
    MENUS
        .iter()
        .flat_map(|(_, _, entries)| entries.iter().map(|e| e.0))
        .filter(|a| matches!(a, Action::Command(_)))
}
