//! Every command a key runs, and the keys that run it in each context.
//!
//! A command's id names it to the key map, automation and MIDI: the
//! `Action` names are kept as they are, and new ids follow
//! their style (lower-case snake_case words, `:` before a parameter, never `/`,
//! which separates an extension's name from its command, as in
//! `<extension>/<command>`). A [`Binding`] says where a key runs the command
//! and how its press is matched; the handler that runs it names it
//! (`bindings::CLIPPING`) and takes its press from `FrameKeys`.
use crate::app::shell::keymap::{Binding, Context, Default, Guards, KeyCode as Key, Mods, Tool};

/// A command: its id and what it does.
pub struct Command {
    pub id: &'static str,
    /// What it does, for Preferences and for a message naming it.
    pub title: &'static str,
    /// False for the text-editing keys (Undo, Redo, Select All), which are the
    /// Edit menu's on macOS.
    pub rebindable: bool,
}

const fn command(id: &'static str, title: &'static str) -> Command {
    Command {
        id,
        title,
        rebindable: true,
    }
}
const fn fixed(id: &'static str, title: &'static str) -> Command {
    Command {
        id,
        title,
        rebindable: false,
    }
}

pub static COMMANDS: &[Command] = &[
    // The automation and MIDI actions (`Action::NAMED`), in their order.
    fixed("undo", "Undo"),
    fixed("redo", "Redo"),
    command("rating:0", "No stars"),
    command("rating:1", "One star"),
    command("rating:2", "Two stars"),
    command("rating:3", "Three stars"),
    command("rating:4", "Four stars"),
    command("rating:5", "Five stars"),
    command("pick", "Pick"),
    command("reject", "Reject"),
    command("unflag", "Unflag"),
    command("label:red", "Label red"),
    command("label:yellow", "Label yellow"),
    command("label:green", "Label green"),
    command("label:blue", "Label blue"),
    command("label:purple", "Label purple"),
    command("label:none", "No label"),
    command("toggle_label:red", "Toggle the red label"),
    command("toggle_label:yellow", "Toggle the yellow label"),
    command("toggle_label:green", "Toggle the green label"),
    command("toggle_label:blue", "Toggle the blue label"),
    command("toggle_label:purple", "Toggle the purple label"),
    command("copy", "Copy settings"),
    command("paste", "Paste settings"),
    command("paste_previous", "Paste settings from previous photo"),
    command("sync", "Sync settings"),
    command("reset", "Reset all settings"),
    command("auto_tone", "Auto settings"),
    command("auto_white_balance", "Auto white balance"),
    command("curve:linear", "Tone curve: linear"),
    command("curve:medium_contrast", "Tone curve: medium contrast"),
    command("curve:strong_contrast", "Tone curve: strong contrast"),
    command("export_dialog", "Export…"),
    command("export_previous", "Export with previous"),
    command("toggle:bw", "Convert to black & white or back to color"),
    command("treatment:bw", "Black & white"),
    command("treatment:color", "Color"),
    command("compare", "Before alone"),
    command("camera_thumbnail", "Camera thumbnail (the embedded JPEG)"),
    command("clipping", "Show shadow and highlight clipping"),
    command("zoom", "Toggle zoom / fit"),
    command("fit", "Fit"),
    command("crop", "Crop & Straighten"),
    command("remove", "Spot removal"),
    command("white_balance", "White balance selector"),
    command("mask", "Masking"),
    command("mixer:hue", "Color mixer: hue"),
    command("mixer:sat", "Color mixer: saturation"),
    command("mixer:lum", "Color mixer: luminance"),
    command("library", "Library"),
    command("develop", "Develop"),
    command("loupe", "Open the Loupe"),
    command("next", "Next photo"),
    command("previous", "Previous photo"),
    command("panels:sides", "Hide / show the side panels"),
    command("panels:all", "Hide / show the side panels and filmstrip"),
    command("panels:left", "Left panel"),
    command("panels:right", "Right panel"),
    command("panels:filmstrip", "Filmstrip"),
    command("panels:presets", "Fold / open Presets, Looks and History"),
    command("chrome", "Hide all but the photo"),
    // Only its key runs it: the messages bar's cross dismisses the messages
    // without it.
    command(
        "messages:dismiss_all",
        "Dismiss the messages in the top bar",
    ),
    command(
        "chrome:show",
        "Leave Lights Out, or else the whole-window mode",
    ),
    command("fullscreen", "Full screen"),
    command("lights_out", "Cycle Lights Out: dim, off, on"),
    command("virtual_copy", "Create virtual copy"),
    command("import_photos", "Import Photos…"),
    command("preferences", "Preferences"),
    command("shortcuts", "Keyboard shortcuts"),
    command("shortcuts:clear_search", "Clear the shortcuts search"),
    command("flag:raise", "Raise the flag"),
    command("flag:lower", "Lower the flag"),
    command("toggle_pick", "Toggle pick"),
    command("rating:lower", "Lower the rating"),
    command("rating:raise", "Raise the rating"),
    command("filters", "Turn the filters off / on"),
    command("library:find", "Search in the Library"),
    command("library:compare", "Compare the active photo with the next"),
    command("library:survey", "Survey the selected photos"),
    command("close_view", "Back to the grid"),
    command("grid:cell_style", "Cycle the grid cell style"),
    command("grid:row_up", "Move the active photo a row up"),
    command("grid:row_down", "Move the active photo a row down"),
    command("grid:page_up", "Move the active photo a page up"),
    command("grid:page_down", "Move the active photo a page down"),
    command("first_photo", "First photo"),
    command("last_photo", "Last photo"),
    command(
        "quick:toggle",
        "Add to or take out of the target collection",
    ),
    command("quick:show", "Show the Quick Collection"),
    command("quick:clear", "Clear the Quick Collection"),
    command("quick:save", "Save the Quick Collection as a collection"),
    command("collection:new", "Create a collection"),
    command("delete", "Move to Trash, or remove from the catalog"),
    command("remove_from_catalog", "Remove from the catalog"),
    command("delete_rejected", "Delete the rejected photos"),
    command("trash", "Move to Trash"),
    command("rename", "Rename the photo, or the selected photos"),
    command("stack:group", "Group into stack"),
    command("stack:unstack", "Unstack"),
    command("stack:toggle", "Collapse / expand the stack"),
    command("stack:to_top", "Move to the top of the stack"),
    command("merge_hdr", "Merge the selected photos to HDR"),
    command("merge_panorama", "Merge the selected photos to a panorama"),
    command("edit_in", "Edit in the first external editor"),
    command("metadata:save", "Save metadata to files"),
    command("rotate_left", "Rotate left"),
    command("rotate_right", "Rotate right"),
    command("reset_crop", "Reset the crop"),
    fixed("select_all", "Select all"),
    command("select_none", "Select none"),
    command("deselect_active", "Deselect the active photo"),
    command("select_flagged", "Select the flagged photos"),
    command(
        "people:confirm",
        "Confirm the faces chosen, or name the groups chosen",
    ),
    command(
        "people:not_them",
        "Say the faces chosen are not this person",
    ),
    command("info", "Cycle photo info"),
    command("compare_view:previous_candidate", "Previous candidate"),
    command("compare_view:next_candidate", "Next candidate"),
    command("compare_view:make_select", "Make the candidate the select"),
    command("compare_view:swap", "Swap select and candidate"),
    command("zoom:100", "Zoom to 100%"),
    command("zoom:in", "Zoom in"),
    command("zoom:out", "Zoom out"),
    command("magnifier", "Magnifier over the photo"),
    command("before_after:copy_to_before", "Copy After to Before"),
    command("before_after:copy_to_after", "Copy Before to After"),
    command("before_after:swap", "Swap Before and After"),
    command(
        "before_after:left_right",
        "Before and after, left and right",
    ),
    command(
        "before_after:top_bottom",
        "Before and after, top and bottom",
    ),
    command("before_after:split", "Before and after, split"),
    command("match_exposures", "Match total exposures"),
    command("auto_sync", "Toggle Auto Sync"),
    command("new_preset", "New Develop Preset"),
    command("new_snapshot", "New Snapshot"),
    command("targeted:tone_curve", "Targeted adjustment: Tone Curve"),
    command("targeted:hue", "Targeted adjustment: Hue"),
    command("targeted:saturation", "Targeted adjustment: Saturation"),
    command("targeted:luminance", "Targeted adjustment: Luminance"),
    command("targeted:black_white", "Targeted adjustment: B&W mix"),
    command("reference_view", "Reference View"),
    command("histogram", "Show the histogram"),
    command("vectorscope", "Show the vectorscope"),
    command(
        "vectorscope_sample_points",
        "Show the vectorscope's sample points",
    ),
    command("guided_upright", "Guided Upright: draw guides"),
    command("tool:finish", "Finish the crop or the guides"),
    command("tool:close", "Put the open tool away"),
    command(
        "tool:delete",
        "Delete the selected spot, guide, red eye or mask",
    ),
    command("brush:smaller", "Smaller brush or red eye (Shift: feather)"),
    command("brush:larger", "Larger brush or red eye (Shift: feather)"),
    command("crop:swap_orientation", "Swap the crop's orientation"),
    command("crop:aspect_lock", "Lock or unlock the crop's aspect"),
    command("crop:next_overlay", "Next crop overlay"),
    command("crop:turn_overlay", "Turn the crop overlay"),
    command("remove:new_source", "New source for the selected spot"),
    command("remove:hide_pins", "Hide spot pins"),
    command("remove:visualize", "Visualize spots"),
    command("generate:send", "Send the area painted to its generator"),
    command(
        "mask:back",
        "Stop aiming, drop the mask not yet drawn, or close Masking",
    ),
    command("mask:overlay", "Show or hide the mask overlay"),
    command("mask:invert", "Invert the selected mask"),
    command("mask:switch_brush", "Switch between brushes A and B"),
    command("mask:new_brush", "New brush mask"),
    command("mask:new_linear", "New linear gradient mask"),
    command("mask:new_radial", "New radial gradient mask"),
    command("mask:new_color_range", "New color range mask"),
    command("mask:new_luminance_range", "New luminance range mask"),
    command("mask:new_entire_image", "New entire image mask"),
    command("mask:new_object", "New object mask"),
    command("mask:new_subject", "New subject mask"),
    command("mask:new_sky", "New sky mask"),
    command("mask:new_background", "New background mask"),
    command("basic:next", "Select the next Basic slider"),
    command("slider_keys", "Turn Slider Keys on or off"),
    command("slider_keys:exposure", "Slider Keys: Exposure"),
    command("slider_keys:contrast", "Slider Keys: Contrast"),
    command("slider_keys:highlights", "Slider Keys: Highlights"),
    command("slider_keys:shadows", "Slider Keys: Shadows"),
    command("slider_keys:whites", "Slider Keys: Whites"),
    command("slider_keys:blacks", "Slider Keys: Blacks"),
    command("slider_keys:temp", "Slider Keys: Temp"),
    command("slider_keys:tint", "Slider Keys: Tint"),
    command("slider_keys:texture", "Slider Keys: Texture"),
    command("slider_keys:clarity", "Slider Keys: Clarity"),
    command("slider_keys:dehaze", "Slider Keys: Dehaze"),
    command("slider_keys:vibrance", "Slider Keys: Vibrance"),
    command("slider_keys:saturation", "Slider Keys: Saturation"),
    command("keyword_set:1", "Keyword Set: slot 1"),
    command("keyword_set:2", "Keyword Set: slot 2"),
    command("keyword_set:3", "Keyword Set: slot 3"),
    command("keyword_set:4", "Keyword Set: slot 4"),
    command("keyword_set:5", "Keyword Set: slot 5"),
    command("keyword_set:6", "Keyword Set: slot 6"),
    command("keyword_set:7", "Keyword Set: slot 7"),
    command("keyword_set:8", "Keyword Set: slot 8"),
    command("keyword_set:9", "Keyword Set: slot 9"),
    command("keyword_set:next", "Next Keyword Set"),
    command("keyword_set:previous", "Previous Keyword Set"),
    command("basic:previous", "Select the previous Basic slider"),
    command(
        "basic:increase",
        "Raise the selected Basic slider (Shift: more, Option: less)",
    ),
    command(
        "basic:decrease",
        "Lower the selected Basic slider (Shift: more, Option: less)",
    ),
    command("develop:category:basic", "Edit: Basic"),
    command("develop:category:color", "Edit: Color"),
    command("develop:category:detail", "Edit: Detail"),
    command("develop:category:optics", "Edit: Optics"),
    command("develop:category:effects", "Edit: Effects"),
    command("develop:category:prev", "Previous Edit category"),
    command("develop:category:next", "Next Edit category"),
    command("develop:presets", "Open Presets"),
    command("develop:looks", "Open Looks"),
    command("develop:history", "Open History"),
];

/// The built-in command `id` names. An extension's command is looked up in the
/// key map's table of them ([`Effective::command`](crate::app::shell::keymap::Effective::command)).
pub fn command_by_id(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// An extension's `[[command]]`, as the registry knows it: `<extension>/<id>`,
/// its title and its one binding, which runs everywhere the usual guards
/// allow. The key map consults these beside [`COMMANDS`] and [`bindings::ALL`]
/// while their extension is enabled.
pub struct Dynamic {
    pub command: Command,
    pub binding: Binding,
}
impl std::fmt::Debug for Dynamic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.command.id)
    }
}
impl PartialEq for Dynamic {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl Eq for Dynamic {}

/// The extension command `id` (`<extension>/<command>`) with `title` and its
/// manifest's default `key`. Bindings are compared by address and hold
/// `'static` names, so each is made once per process and kept: an id is
/// interned once, and a command once per title and key it is declared with
/// (a few per extension version a session loads).
pub fn extension_command(
    id: &str,
    title: &str,
    key: Option<crate::app::shell::keymap::Chord>,
) -> &'static Dynamic {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};
    type Made = HashMap<(String, String, Option<String>), &'static Dynamic>;
    static IDS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static MADE: Mutex<Option<Made>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let made = made.get_or_insert_with(HashMap::new);
    let identity = (
        id.to_string(),
        title.to_string(),
        key.map(|k| k.to_string()),
    );
    if let Some(dynamic) = made.get(&identity) {
        return dynamic;
    }
    let id: &'static str = {
        let mut ids = IDS.lock().unwrap_or_else(PoisonError::into_inner);
        match ids.iter().find(|i| **i == id) {
            Some(i) => i,
            None => {
                let interned: &'static str = Box::leak(id.to_string().into_boxed_str());
                ids.push(interned);
                interned
            }
        }
    };
    let title: &'static str = Box::leak(title.to_string().into_boxed_str());
    let defaults: &'static [Default] = match key {
        Some(chord) => Box::leak(Box::new([Default::user(chord, None)])),
        None => &[],
    };
    let dynamic: &'static Dynamic = Box::leak(Box::new(Dynamic {
        command: command(id, title),
        binding: Binding::new(id, Context::Everywhere, defaults),
    }));
    made.insert(identity, dynamic);
    dynamic
}

/// Declares each binding as a static, and [`bindings::ALL`] as all of them.
macro_rules! bindings {
    ($($(#[$doc:meta])* $name:ident = $value:expr;)*) => {
        $($(#[$doc])* pub static $name: Binding = $value;)*
        /// Every binding, for the registry's checks.
        #[cfg_attr(not(test), allow(dead_code, reason = "the registry's tests check them all"))]
        pub static ALL: &[&Binding] = &[$(&$name),*];
    };
}

/// The bindings, named for the handler that takes their presses. Each chord
/// names its modifiers exactly. A binding's variants are passed to its
/// command, and on a punctuation key Shift and Alt are free unless the chord
/// names or rejects them ([`Chord::free`](crate::app::shell::keymap::Chord::free)).
pub mod bindings {
    use super::*;
    use Context::{
        Compare, Develop, Everywhere, Grid, Library, Loupe, LoupeZoom, People, PhotoViews,
        ShortcutSheet, Survey,
    };

    const NONE: Mods = Mods::NONE;
    const CMD: Mods = Mods::CMD;
    const ALT: Mods = Mods::ALT;
    const SHIFT: Mods = Mods::SHIFT;
    const CMD_SHIFT: Mods = CMD.with(SHIFT);
    const CMD_ALT: Mods = CMD.with(ALT);
    const CMD_ALT_SHIFT: Mods = CMD_ALT.with(SHIFT);
    const ALT_SHIFT: Mods = ALT.with(SHIFT);

    const fn d(keys: &'static [Key], mods: Mods) -> Default {
        Default::new(keys, mods)
    }
    const fn b(command: &'static str, context: Context, defaults: &'static [Default]) -> Binding {
        Binding::new(command, context, defaults)
    }
    /// A rating, flag or label key: by what it types, the number row by its
    /// place, once per press. Alt types other symbols on the punctuation keys.
    /// Its binding passes Shift on, to go on to the next photo.
    const fn rate(keys: &'static [Key]) -> Default {
        Default::new(keys, NONE)
            .typed()
            .once_per_press()
            .rejecting(ALT)
    }
    /// The rating, flag and label keys' binding, Shift going on to the next photo.
    const fn rating(command: &'static str, defaults: &'static [Default]) -> Binding {
        b(command, Everywhere, defaults).variant(SHIFT)
    }
    /// Develop's Delete, Masking's and the panel keys stop with a menu open as well;
    /// the panel keys also while a control has the focus, where Tab moves it.
    const NO_POPUP: Guards = Guards::TYPING
        .with(Guards::POPUP)
        .with(Guards::BUSY)
        .with(Guards::MODAL);
    const PANEL: Guards = NO_POPUP.with(Guards::FOCUS);
    const DELETE_KEYS: &[Key] = &[Key::Delete, Key::Backspace];
    const OPEN_BRACKETS: &[Key] = &[Key::OpenBracket, Key::OpenCurlyBracket];
    const CLOSE_BRACKETS: &[Key] = &[Key::CloseBracket, Key::CloseCurlyBracket];
    const SLASHES: &[Key] = &[Key::Slash, Key::Questionmark];

    bindings! {
        // The message line and the window (`Editor::draw`).
        DISMISS_MESSAGES = b("messages:dismiss_all", Everywhere, &[
            d(&[Key::Escape], SHIFT),
        ]).consuming().guarded(Guards::MODAL);
        SHOW_CHROME = b("chrome:show", Everywhere, &[d(&[Key::Escape], NONE)])
            .consuming()
            .guarded(Guards::MODAL.with(Guards::POPUP));
        // The window's own full screen (`Editor::fullscreen_key`). A Mac has
        // the View menu's Enter Full Screen and the system's keys for it.
        FULLSCREEN = b("fullscreen", Everywhere, &[
            d(&[Key::F11], NONE).not_macos().once_per_press(),
        ]).consuming().guarded(Guards::MODAL);

        // Rating, flag and label keys (`photo_metadata::shortcut`), in the
        // order they are matched.
        FLAG_RAISE = b("flag:raise", Everywhere, &[d(&[Key::ArrowUp], CMD).once_per_press()]);
        FLAG_LOWER = b("flag:lower", Everywhere, &[d(&[Key::ArrowDown], CMD).once_per_press()]);
        RATING_0 = rating("rating:0", &[rate(&[Key::Num0])]);
        RATING_1 = rating("rating:1", &[rate(&[Key::Num1])]);
        RATING_2 = rating("rating:2", &[rate(&[Key::Num2])]);
        RATING_3 = rating("rating:3", &[rate(&[Key::Num3])]);
        RATING_4 = rating("rating:4", &[rate(&[Key::Num4])]);
        RATING_5 = rating("rating:5", &[rate(&[Key::Num5])]);
        LABEL_RED = rating("toggle_label:red", &[rate(&[Key::Num6])]);
        LABEL_YELLOW = rating("toggle_label:yellow", &[rate(&[Key::Num7])]);
        LABEL_GREEN = rating("toggle_label:green", &[rate(&[Key::Num8])]);
        LABEL_BLUE = rating("toggle_label:blue", &[rate(&[Key::Num9])]);
        PICK = rating("pick", &[rate(&[Key::P])]);
        UNFLAG = rating("unflag", &[rate(&[Key::U])]);
        REJECT = rating("reject", &[rate(&[Key::X])]);
        TOGGLE_PICK = rating("toggle_pick", &[rate(&[Key::Backtick])]);
        // Shift+[ and Shift+] type `{` and `}` on US layouts.
        RATING_LOWER = rating("rating:lower", &[rate(OPEN_BRACKETS)]);
        RATING_RAISE = rating("rating:raise", &[rate(CLOSE_BRACKETS)]);
        // No key by default; a key the user gives them runs them as these do.
        SET_LABEL_RED = rating("label:red", &[]);
        SET_LABEL_YELLOW = rating("label:yellow", &[]);
        SET_LABEL_GREEN = rating("label:green", &[]);
        SET_LABEL_BLUE = rating("label:blue", &[]);
        SET_LABEL_PURPLE = rating("label:purple", &[]);
        SET_LABEL_NONE = rating("label:none", &[]);
        LABEL_PURPLE = rating("toggle_label:purple", &[]);

        // The Library's views (`Library::selection_keys`).
        // From the search field too, but not with a menu open.
        FILTERS = b("filters", Library, &[d(&[Key::L], CMD).once_per_press()])
            .guarded(Guards::POPUP.with(Guards::BUSY).with(Guards::MODAL));
        // Lightroom's Find: the grid's Search field, from any Library view.
        LIBRARY_FIND = b("library:find", Library, &[d(&[Key::F], CMD).once_per_press()])
            .guarded(Guards::POPUP.with(Guards::BUSY).with(Guards::MODAL));
        // Create Collection…, as Lightroom's Library has it.
        NEW_COLLECTION = b("collection:new", Library, &[d(&[Key::N], CMD).once_per_press()])
            .guarded(Guards::POPUP.with(Guards::BUSY).with(Guards::MODAL));
        GRID_LOUPE = b("loupe", Grid, &[d(&[Key::E], NONE), d(&[Key::Enter], NONE)]);
        GRID_COMPARE = b("library:compare", Grid, &[d(&[Key::C], NONE)]);
        GRID_SURVEY = b("library:survey", Grid, &[d(&[Key::N], NONE)]);
        GRID_CELL_STYLE = b("grid:cell_style", Grid, &[d(&[Key::J], NONE).once_per_press()]);
        GRID_QUICK_TOGGLE = b("quick:toggle", Grid, &[d(&[Key::B], NONE).once_per_press()]);
        GRID_QUICK_SHOW = b("quick:show", Grid, &[d(&[Key::B], CMD).once_per_press()]);
        GRID_QUICK_CLEAR = b("quick:clear", Grid, &[d(&[Key::B], CMD_SHIFT).once_per_press()]);
        GRID_QUICK_SAVE = b("quick:save", Grid, &[d(&[Key::B], CMD_ALT).once_per_press()]);
        GRID_DELETE = b("delete", Grid, &[d(DELETE_KEYS, NONE).once_per_press()]);
        GRID_REMOVE_FROM_CATALOG = b("remove_from_catalog", Grid, &[
            d(DELETE_KEYS, ALT).once_per_press(),
        ]);
        GRID_DELETE_REJECTED = b("delete_rejected", Grid, &[
            d(DELETE_KEYS, CMD).once_per_press(),
        ]);
        GRID_TRASH = b("trash", Grid, &[d(DELETE_KEYS, CMD_ALT_SHIFT).once_per_press()]);
        GRID_RENAME = b("rename", Grid, &[d(&[Key::F2], NONE).once_per_press()]);
        STACK_GROUP = b("stack:group", Grid, &[d(&[Key::G], CMD).once_per_press()]);
        STACK_UNSTACK = b("stack:unstack", Grid, &[d(&[Key::G], CMD_SHIFT).once_per_press()]);
        GRID_STACK_TOGGLE = b("stack:toggle", Grid, &[d(&[Key::S], NONE).once_per_press()]);
        GRID_STACK_TO_TOP = b("stack:to_top", Grid, &[d(&[Key::S], SHIFT).once_per_press()]);
        GRID_SELECT_ALL = b("select_all", Grid, &[d(&[Key::A], CMD)]);
        // The People view (`Library::people_keys`): on a person's page the faces of
        // one section, in the overview the unnamed groups.
        PEOPLE_SELECT_ALL = b("select_all", People, &[d(&[Key::A], CMD)]);
        PEOPLE_CONFIRM = b("people:confirm", People, &[d(&[Key::Enter], NONE).once_per_press()]);
        PEOPLE_NOT_THEM = b("people:not_them", People, &[d(DELETE_KEYS, NONE).once_per_press()]);
        GRID_SELECT_NONE = b("select_none", Grid, &[d(&[Key::D], CMD)]);
        GRID_DESELECT_ACTIVE = b("deselect_active", Grid, &[d(&[Key::Slash], NONE)]);
        GRID_SELECT_FLAGGED = b("select_flagged", Grid, &[d(&[Key::A], CMD_ALT)]);
        // Shift extends the selection.
        GRID_PREVIOUS = b("previous", Grid, &[d(&[Key::ArrowLeft], NONE)]).variant(SHIFT);
        GRID_NEXT = b("next", Grid, &[d(&[Key::ArrowRight], NONE)]).variant(SHIFT);
        GRID_ROW_UP = b("grid:row_up", Grid, &[d(&[Key::ArrowUp], NONE)]).variant(SHIFT);
        GRID_ROW_DOWN = b("grid:row_down", Grid, &[d(&[Key::ArrowDown], NONE)]).variant(SHIFT);
        GRID_PAGE_UP = b("grid:page_up", Grid, &[d(&[Key::PageUp], NONE)]).variant(SHIFT);
        GRID_PAGE_DOWN = b("grid:page_down", Grid, &[d(&[Key::PageDown], NONE)]).variant(SHIFT);
        GRID_FIRST = b("first_photo", Grid, &[d(&[Key::Home], NONE)]).variant(SHIFT);
        GRID_LAST = b("last_photo", Grid, &[d(&[Key::End], NONE)]).variant(SHIFT);

        // Shift extends the selection, as in the grid.
        LOUPE_PREVIOUS = b("previous", Loupe, &[
            d(&[Key::ArrowLeft, Key::ArrowUp], NONE).off_card(),
        ]).variant(SHIFT);
        LOUPE_NEXT = b("next", Loupe, &[
            d(&[Key::ArrowRight, Key::ArrowDown], NONE).off_card(),
        ]).variant(SHIFT);
        LOUPE_FIRST = b("first_photo", Loupe, &[d(&[Key::Home], NONE).off_card()]).variant(SHIFT);
        LOUPE_LAST = b("last_photo", Loupe, &[d(&[Key::End], NONE).off_card()]).variant(SHIFT);
        LOUPE_CLOSE = b("close_view", Loupe, &[d(&[Key::Escape], NONE)]);
        LOUPE_DELETE = b("delete", Loupe, &[d(DELETE_KEYS, NONE).once_per_press().off_card()]);
        LOUPE_REMOVE_FROM_CATALOG = b("remove_from_catalog", Loupe, &[
            d(DELETE_KEYS, ALT).once_per_press().off_card(),
        ]);
        LOUPE_DELETE_REJECTED = b("delete_rejected", Loupe, &[
            d(DELETE_KEYS, CMD).once_per_press().off_card(),
        ]);
        LOUPE_TRASH = b("trash", Loupe, &[
            d(DELETE_KEYS, CMD_ALT_SHIFT).once_per_press().off_card(),
        ]);
        LOUPE_RENAME = b("rename", Loupe, &[d(&[Key::F2], NONE).once_per_press().off_card()]);
        LOUPE_COMPARE = b("library:compare", Loupe, &[d(&[Key::C], NONE).off_card()]);
        LOUPE_SURVEY = b("library:survey", Loupe, &[d(&[Key::N], NONE).off_card()]);
        LOUPE_QUICK_TOGGLE = b("quick:toggle", Loupe, &[
            d(&[Key::B], NONE).once_per_press().off_card(),
        ]);
        LOUPE_QUICK_SHOW = b("quick:show", Loupe, &[
            d(&[Key::B], CMD).once_per_press().off_card(),
        ]);
        LOUPE_QUICK_CLEAR = b("quick:clear", Loupe, &[
            d(&[Key::B], CMD_SHIFT).once_per_press().off_card(),
        ]);
        LOUPE_QUICK_SAVE = b("quick:save", Loupe, &[
            d(&[Key::B], CMD_ALT).once_per_press().off_card(),
        ]);
        LOUPE_INFO = b("info", Loupe, &[d(&[Key::I], NONE).once_per_press()]);
        LOUPE_STACK_TOGGLE = b("stack:toggle", Loupe, &[
            d(&[Key::S], NONE).once_per_press().off_card(),
        ]);
        LOUPE_STACK_TO_TOP = b("stack:to_top", Loupe, &[
            d(&[Key::S], SHIFT).once_per_press().off_card(),
        ]);

        // Compare and Survey take B first.
        COMPARE_QUICK_TOGGLE = b("quick:toggle", Compare, &[
            d(&[Key::B], NONE).once_per_press().off_card(),
        ]);
        COMPARE_QUICK_SHOW = b("quick:show", Compare, &[
            d(&[Key::B], CMD).once_per_press().off_card(),
        ]);
        COMPARE_QUICK_CLEAR = b("quick:clear", Compare, &[
            d(&[Key::B], CMD_SHIFT).once_per_press().off_card(),
        ]);
        COMPARE_QUICK_SAVE = b("quick:save", Compare, &[
            d(&[Key::B], CMD_ALT).once_per_press().off_card(),
        ]);
        COMPARE_PREVIOUS = b("compare_view:previous_candidate", Compare, &[
            d(&[Key::ArrowLeft], NONE),
        ]);
        COMPARE_NEXT = b("compare_view:next_candidate", Compare, &[d(&[Key::ArrowRight], NONE)]);
        COMPARE_MAKE_SELECT = b("compare_view:make_select", Compare, &[
            d(&[Key::ArrowUp], NONE).once_per_press(),
        ]);
        COMPARE_SWAP = b("compare_view:swap", Compare, &[
            d(&[Key::ArrowDown], NONE).once_per_press(),
        ]);
        COMPARE_ZOOM = b("zoom", Compare, &[d(&[Key::Z], NONE).once_per_press()]);
        COMPARE_CLOSE = b("close_view", Compare, &[d(&[Key::Escape], NONE)]);
        COMPARE_LOUPE = b("loupe", Compare, &[d(&[Key::E, Key::Enter], NONE).off_card()]);
        COMPARE_SURVEY = b("library:survey", Compare, &[d(&[Key::N], NONE).off_card()]);

        SURVEY_QUICK_TOGGLE = b("quick:toggle", Survey, &[
            d(&[Key::B], NONE).once_per_press().off_card(),
        ]);
        SURVEY_QUICK_SHOW = b("quick:show", Survey, &[
            d(&[Key::B], CMD).once_per_press().off_card(),
        ]);
        SURVEY_QUICK_CLEAR = b("quick:clear", Survey, &[
            d(&[Key::B], CMD_SHIFT).once_per_press().off_card(),
        ]);
        SURVEY_QUICK_SAVE = b("quick:save", Survey, &[
            d(&[Key::B], CMD_ALT).once_per_press().off_card(),
        ]);
        SURVEY_PREVIOUS = b("previous", Survey, &[
            d(&[Key::ArrowLeft, Key::ArrowUp], NONE).off_card(),
        ]);
        SURVEY_NEXT = b("next", Survey, &[
            d(&[Key::ArrowRight, Key::ArrowDown], NONE).off_card(),
        ]);
        SURVEY_CLOSE = b("close_view", Survey, &[d(&[Key::Escape], NONE)]);
        SURVEY_LOUPE = b("loupe", Survey, &[d(&[Key::E, Key::Enter], NONE).off_card()]);
        SURVEY_COMPARE = b("library:compare", Survey, &[d(&[Key::C], NONE).off_card()]);

        // Undo and redo in the Library (`Editor::workspace_shortcuts`); Develop
        // has its own.
        LIBRARY_REDO = b("redo", Library, &[
            d(&[Key::Z], CMD_SHIFT),
            d(&[Key::Y], CMD).not_macos().off_card(),
        ]).consuming();
        LIBRARY_UNDO = b("undo", Library, &[d(&[Key::Z], CMD)]).consuming();
        // The workspace's keys (`Editor::workspace_shortcuts`).
        LIBRARY = b("library", Everywhere, &[d(&[Key::G], NONE)]);
        LOUPE_FROM_DEVELOP = b("loupe", Develop, &[d(&[Key::E], NONE)]);
        VIRTUAL_COPY = b("virtual_copy", Everywhere, &[d(&[Key::Quote], CMD).once_per_press()]);
        IMPORT_PHOTOS = b("import_photos", Everywhere, &[d(&[Key::I], CMD_SHIFT).once_per_press()]);
        // Lightroom's Ctrl+H is Hide on a Mac: no key by default.
        MERGE_HDR = b("merge_hdr", Everywhere, &[]);
        // Lightroom's Ctrl+M is Minimize on a Mac: no key by default.
        MERGE_PANO = b("merge_panorama", Everywhere, &[]);
        // Lightroom's Edit in Photoshop.
        EDIT_IN = b("edit_in", Everywhere, &[d(&[Key::E], CMD).once_per_press()]);
        // Lightroom's Save Metadata to File (works while typing to flush first).
        SAVE_METADATA = b("metadata:save", Everywhere, &[d(&[Key::S], CMD).once_per_press()])
            .consuming()
            .guarded(Guards::BUSY.with(Guards::MODAL));
        CHROME = b("chrome", Everywhere, &[d(&[Key::F], NONE).once_per_press()]).once();
        DEVELOP = b("develop", Everywhere, &[d(&[Key::D], NONE)]);

        // `Editor::preferences_shortcut` and the reference card's window.
        // Both work while typing.
        PREFERENCES = b("preferences", Everywhere, &[d(&[Key::Comma], CMD)])
            .consuming()
            .guarded(Guards::BUSY.with(Guards::MODAL));
        SHORTCUTS = b("shortcuts", Everywhere, &[d(&[Key::Slash], CMD)])
            .consuming()
            .guarded(Guards::MODAL);
        SHORTCUTS_CLOSE = b("shortcuts", ShortcutSheet, &[
            d(&[Key::Slash], CMD).off_card(),
        ]).consuming();
        SHORTCUTS_CLEAR_SEARCH = b("shortcuts:clear_search", ShortcutSheet, &[
            d(&[Key::Escape], NONE).off_card(),
        ]).consuming();

        // `Editor::panel_keys`, in its order.
        PANELS_ALL = b("panels:all", Everywhere, &[d(&[Key::Tab], SHIFT)])
            .consuming()
            .guarded(PANEL);
        PANELS_SIDES = b("panels:sides", Everywhere, &[d(&[Key::Tab], NONE)])
            .consuming()
            .guarded(PANEL);
        PANELS_PRESETS = b("panels:presets", Everywhere, &[d(&[Key::F8], SHIFT)])
            .consuming()
            .guarded(PANEL);
        PANELS_LEFT = b("panels:left", Everywhere, &[d(&[Key::F7], NONE)])
            .consuming()
            .guarded(PANEL);
        PANELS_RIGHT = b("panels:right", Everywhere, &[d(&[Key::F8], NONE)])
            .consuming()
            .guarded(PANEL);
        PANELS_FILMSTRIP = b("panels:filmstrip", Everywhere, &[d(&[Key::F6], NONE)])
            .consuming()
            .guarded(PANEL);
        LIGHTS_OUT = b("lights_out", Everywhere, &[d(&[Key::L], NONE).once_per_press()])
            .consuming()
            .guarded(PANEL);

        // `Editor::library_workspace`: on the Library's selection.
        LIBRARY_EXPORT = b("export_dialog", Library, &[d(&[Key::E], CMD_SHIFT).once_per_press()]);
        LIBRARY_EXPORT_PREVIOUS = b("export_previous", Library, &[
            d(&[Key::E], CMD_ALT_SHIFT).once_per_press(),
        ]);
        LIBRARY_SYNC = b("sync", Library, &[d(&[Key::S], CMD_SHIFT)]).consuming();
        LIBRARY_PASTE = b("paste", Library, &[d(&[Key::V], CMD_SHIFT)]).consuming();
        LIBRARY_AUTO = b("auto_tone", Library, &[d(&[Key::U], CMD_SHIFT)]).consuming();
        // Lightroom's Rotate Left and Rotate Right.
        LIBRARY_ROTATE_LEFT = b("rotate_left", Library, &[d(OPEN_BRACKETS, CMD).once_per_press()]);
        LIBRARY_ROTATE_RIGHT = b("rotate_right", Library, &[d(CLOSE_BRACKETS, CMD).once_per_press()]);
        // Lightroom's Keyword Set keys: the number row by its place, as Alt
        // types other symbols on it.
        KEYWORD_SET_1 = b("keyword_set:1", Library, &[d(&[Key::Num1], ALT).placed().once_per_press()]);
        KEYWORD_SET_2 = b("keyword_set:2", Library, &[d(&[Key::Num2], ALT).placed().once_per_press()]);
        KEYWORD_SET_3 = b("keyword_set:3", Library, &[d(&[Key::Num3], ALT).placed().once_per_press()]);
        KEYWORD_SET_4 = b("keyword_set:4", Library, &[d(&[Key::Num4], ALT).placed().once_per_press()]);
        KEYWORD_SET_5 = b("keyword_set:5", Library, &[d(&[Key::Num5], ALT).placed().once_per_press()]);
        KEYWORD_SET_6 = b("keyword_set:6", Library, &[d(&[Key::Num6], ALT).placed().once_per_press()]);
        KEYWORD_SET_7 = b("keyword_set:7", Library, &[d(&[Key::Num7], ALT).placed().once_per_press()]);
        KEYWORD_SET_8 = b("keyword_set:8", Library, &[d(&[Key::Num8], ALT).placed().once_per_press()]);
        KEYWORD_SET_9 = b("keyword_set:9", Library, &[d(&[Key::Num9], ALT).placed().once_per_press()]);
        KEYWORD_SET_NEXT = b("keyword_set:next", Library, &[d(&[Key::Num0], ALT).placed().once_per_press()]);
        KEYWORD_SET_PREVIOUS = b("keyword_set:previous", Library, &[
            d(&[Key::Num0], ALT_SHIFT).placed().once_per_press(),
        ]);

        // `Editor::zoom_keys`, in the Library's Loupe and in Develop.
        // Cmd+Option+0 is Lightroom's 100%.
        ZOOM_100 = b("zoom:100", LoupeZoom, &[
            d(&[Key::Num0], CMD).typed(),
            d(&[Key::Num0], CMD_ALT).typed().off_card(),
        ]);
        ZOOM_FIT = b("fit", LoupeZoom, &[d(&[Key::Num1], CMD).typed()]);
        // Cmd++ for a layout with a key of its own for `+`; US layouts type it
        // as Cmd+Shift+=, which is Cmd+= on a punctuation key.
        ZOOM_IN = b("zoom:in", LoupeZoom, &[d(&[Key::Equals, Key::Plus], CMD)]);
        ZOOM_OUT = b("zoom:out", LoupeZoom, &[d(&[Key::Minus], CMD)]);
        ZOOM = b("zoom", LoupeZoom, &[d(&[Key::Z], NONE).once_per_press()]);
        MAGNIFIER = b("magnifier", PhotoViews, &[d(&[Key::Z], SHIFT).once_per_press()]);

        // Develop (`Editor::develop_delete_key`, `Editor::develop_shortcuts`).
        DEVELOP_DELETE = b("delete", Develop, &[
            d(DELETE_KEYS, NONE).once_per_press().off_card(),
        ]).guarded(NO_POPUP);
        DEVELOP_REMOVE_FROM_CATALOG = b("remove_from_catalog", Develop, &[
            d(DELETE_KEYS, ALT).once_per_press().off_card(),
        ]).guarded(NO_POPUP);
        DEVELOP_DELETE_REJECTED = b("delete_rejected", Develop, &[
            d(DELETE_KEYS, CMD).once_per_press().off_card(),
        ]).guarded(NO_POPUP);
        DEVELOP_TRASH = b("trash", Develop, &[
            d(DELETE_KEYS, CMD_ALT_SHIFT).once_per_press().off_card(),
        ]).guarded(NO_POPUP);
        COPY_TO_BEFORE = b("before_after:copy_to_before", Develop, &[
            d(&[Key::ArrowLeft], CMD_ALT_SHIFT),
        ]);
        COPY_TO_AFTER = b("before_after:copy_to_after", Develop, &[
            d(&[Key::ArrowRight], CMD_ALT_SHIFT),
        ]);
        SWAP_BEFORE_AFTER = b("before_after:swap", Develop, &[d(&[Key::ArrowUp], CMD_ALT_SHIFT)]);
        // Shift extends the filmstrip's selection.
        NEXT = b("next", Develop, &[d(&[Key::ArrowRight], NONE)]).variant(SHIFT);
        PREVIOUS = b("previous", Develop, &[d(&[Key::ArrowLeft], NONE)]).variant(SHIFT);
        BEFORE_AFTER_LEFT_RIGHT = b("before_after:left_right", Develop, &[
            d(&[Key::Y], NONE).once_per_press(),
        ]);
        BEFORE_AFTER_TOP_BOTTOM = b("before_after:top_bottom", Develop, &[
            d(&[Key::Y], ALT).once_per_press(),
        ]);
        BEFORE_AFTER_SPLIT = b("before_after:split", Develop, &[
            d(&[Key::Y], SHIFT).once_per_press(),
        ]);
        COPY_SETTINGS = b("copy", Develop, &[d(&[Key::C], CMD_SHIFT)]);
        PASTE_SETTINGS = b("paste", Develop, &[d(&[Key::V], CMD_SHIFT)]);
        PASTE_PREVIOUS = b("paste_previous", Develop, &[d(&[Key::V], CMD_ALT).once_per_press()]);
        MATCH_EXPOSURES = b("match_exposures", Develop, &[
            d(&[Key::M], CMD_ALT_SHIFT).once_per_press(),
        ]);
        AUTO_SYNC = b("auto_sync", Develop, &[d(&[Key::A], CMD_ALT_SHIFT).once_per_press()]);
        NEW_PRESET = b("new_preset", Develop, &[d(&[Key::N], CMD_SHIFT)]);
        // Lightroom's New Snapshot.
        NEW_SNAPSHOT = b("new_snapshot", Develop, &[d(&[Key::N], CMD).once_per_press()])
            .guarded(NO_POPUP);
        TARGETED_TONE_CURVE = b("targeted:tone_curve", Develop, &[
            d(&[Key::T], CMD_ALT_SHIFT).once_per_press(),
        ]);
        TARGETED_HUE = b("targeted:hue", Develop, &[
            d(&[Key::H], CMD_ALT_SHIFT).once_per_press(),
        ]);
        TARGETED_SATURATION = b("targeted:saturation", Develop, &[
            d(&[Key::S], CMD_ALT_SHIFT).once_per_press(),
        ]);
        TARGETED_LUMINANCE = b("targeted:luminance", Develop, &[
            d(&[Key::L], CMD_ALT_SHIFT).once_per_press(),
        ]);
        TARGETED_BLACK_WHITE = b("targeted:black_white", Develop, &[
            d(&[Key::G], CMD_ALT_SHIFT).once_per_press(),
        ]);
        DEVELOP_SYNC = b("sync", Develop, &[d(&[Key::S], CMD_SHIFT)]);
        RESET = b("reset", Develop, &[d(&[Key::R], CMD_SHIFT)]);
        TOGGLE_BLACK_WHITE = b("toggle:bw", Develop, &[d(&[Key::V], NONE).once_per_press()]);
        DEVELOP_AUTO = b("auto_tone", Develop, &[d(&[Key::U], CMD_SHIFT)]);
        ROTATE_LEFT = b("rotate_left", Develop, &[d(OPEN_BRACKETS, CMD).once_per_press()]);
        ROTATE_RIGHT = b("rotate_right", Develop, &[d(CLOSE_BRACKETS, CMD).once_per_press()]);
        // Lightroom's Reset Crop.
        RESET_CROP = b("reset_crop", Develop, &[d(&[Key::R], CMD_ALT).once_per_press()]);
        DEVELOP_EXPORT = b("export_dialog", Develop, &[d(&[Key::E], CMD_SHIFT).once_per_press()]);
        DEVELOP_EXPORT_PREVIOUS = b("export_previous", Develop, &[
            d(&[Key::E], CMD_ALT_SHIFT).once_per_press(),
        ]);
        DEVELOP_SELECT_ALL = b("select_all", Develop, &[d(&[Key::A], CMD)]);
        DEVELOP_SELECT_NONE = b("select_none", Develop, &[d(&[Key::D], CMD)]);
        DEVELOP_SELECT_FLAGGED = b("select_flagged", Develop, &[d(&[Key::A], CMD_ALT)]);
        DEVELOP_UNDO = b("undo", Develop, &[d(&[Key::Z], CMD).off_card()]);
        DEVELOP_REDO = b("redo", Develop, &[d(&[Key::Z], CMD_SHIFT).off_card()]);
        /// Ctrl+Y, read apart from Cmd+Z: both in one frame undo and redo.
        DEVELOP_REDO_Y = b("redo", Develop, &[d(&[Key::Y], CMD).not_macos().off_card()]);
        CROP = b("crop", Develop, &[d(&[Key::C], NONE).off_card(), d(&[Key::R], NONE)]).once();
        REFERENCE_VIEW = b("reference_view", Develop, &[d(&[Key::R], SHIFT)]);
        DEVELOP_INFO = b("info", Develop, &[d(&[Key::I], NONE).once_per_press()]);
        CLIPPING = b("clipping", Develop, &[d(&[Key::J], NONE)]);
        SLIDER_KEYS = b("slider_keys", Develop, &[d(&[Key::K], SHIFT).once_per_press()]);
        // Slider Keys' sliders (`Editor::slider_keys`), by their place: held,
        // each moves its slider with the arrows and the wheel while the mode is on.
        SLIDER_EXPOSURE = b("slider_keys:exposure", Context::SliderKeys, &[d(&[Key::E], NONE).placed()]);
        SLIDER_CONTRAST = b("slider_keys:contrast", Context::SliderKeys, &[d(&[Key::C], NONE).placed()]);
        SLIDER_HIGHLIGHTS = b("slider_keys:highlights", Context::SliderKeys, &[d(&[Key::H], NONE).placed()]);
        SLIDER_SHADOWS = b("slider_keys:shadows", Context::SliderKeys, &[d(&[Key::S], NONE).placed()]);
        SLIDER_WHITES = b("slider_keys:whites", Context::SliderKeys, &[d(&[Key::W], NONE).placed()]);
        SLIDER_BLACKS = b("slider_keys:blacks", Context::SliderKeys, &[d(&[Key::B], NONE).placed()]);
        SLIDER_TEMP = b("slider_keys:temp", Context::SliderKeys, &[d(&[Key::T], NONE).placed()]);
        SLIDER_TINT = b("slider_keys:tint", Context::SliderKeys, &[d(&[Key::G], NONE).placed()]);
        SLIDER_TEXTURE = b("slider_keys:texture", Context::SliderKeys, &[d(&[Key::X], NONE).placed()]);
        SLIDER_CLARITY = b("slider_keys:clarity", Context::SliderKeys, &[d(&[Key::L], NONE).placed()]);
        SLIDER_DEHAZE = b("slider_keys:dehaze", Context::SliderKeys, &[d(&[Key::D], NONE).placed()]);
        SLIDER_VIBRANCE = b("slider_keys:vibrance", Context::SliderKeys, &[d(&[Key::V], NONE).placed()]);
        SLIDER_SATURATION = b("slider_keys:saturation", Context::SliderKeys, &[d(&[Key::A], NONE).placed()]);
        // No key by default: Lightroom's Ctrl+0 shows or hides its Histogram
        // panel, a panel RAWmakase's histogram isn't.
        HISTOGRAM = b("histogram", Develop, &[]);
        // No key by default: Lightroom has no vectorscope to take one from.
        VECTORSCOPE = b("vectorscope", Develop, &[]);
        VECTORSCOPE_SAMPLE_POINTS = b("vectorscope_sample_points", Develop, &[]);
        // Shift+\ arrives as | on most layouts. A German Mac types | with
        // Option+7 and \ with Option+Shift+7: Alt is free on punctuation.
        CAMERA_THUMBNAIL = b("camera_thumbnail", Develop, &[
            d(&[Key::Pipe], NONE).off_card(),
            d(&[Key::Backslash], SHIFT),
        ]);
        // Shift+\ is the camera thumbnail's.
        BEFORE_ONLY = b("compare", Develop, &[d(&[Key::Backslash], NONE).rejecting(SHIFT)]);
        FINISH_CROP = b("tool:finish", Context::Tool(Tool::Crop), &[d(&[Key::Enter], NONE)]);
        FINISH_GUIDED = b("tool:finish", Context::Tool(Tool::Guided), &[
            d(&[Key::Enter], NONE).off_card(),
        ]);
        WHITE_BALANCE = b("white_balance", Develop, &[d(&[Key::W], NONE)]);
        REMOVE = b("remove", Develop, &[d(&[Key::Q], NONE)]);
        MASK = b("mask", Develop, &[d(&[Key::W], SHIFT)]);
        GUIDED_UPRIGHT = b("guided_upright", Develop, &[d(&[Key::T], SHIFT)]);
        /// Any tool but Masking, which takes Escape itself.
        CLOSE_TOOL = b("tool:close", Develop, &[d(&[Key::Escape], NONE)]);
        /// Puts Masking away at once, leaving nothing behind. No key by default:
        /// Escape goes back step by step (`MASK_BACK`).
        CLOSE_MASKING = b("tool:close", Context::Tool(Tool::Mask), &[]);
        NEW_BRUSH_MASK = b("mask:new_brush", Develop, &[d(&[Key::K], NONE)]);
        NEW_LINEAR_MASK = b("mask:new_linear", Develop, &[d(&[Key::M], NONE)]);
        NEW_RADIAL_MASK = b("mask:new_radial", Develop, &[d(&[Key::M], SHIFT)]);
        NEW_COLOR_RANGE_MASK = b("mask:new_color_range", Develop, &[d(&[Key::J], SHIFT)]);
        NEW_LUMINANCE_RANGE_MASK = b("mask:new_luminance_range", Develop, &[]);
        NEW_ENTIRE_IMAGE_MASK = b("mask:new_entire_image", Develop, &[]);
        NEW_OBJECT_MASK = b("mask:new_object", Develop, &[]);
        NEW_SUBJECT_MASK = b("mask:new_subject", Develop, &[]);
        NEW_SKY_MASK = b("mask:new_sky", Develop, &[]);
        NEW_BACKGROUND_MASK = b("mask:new_background", Develop, &[]);
        // Develop right-rail Edit categories (Option+1..5 by place so non-US
        // layouts stay consistent, Option+Up/Down to step; Presets/Looks/History
        // are unbound by default to avoid German macOS Option+7 = `|`).
        DEVELOP_CATEGORY_BASIC = b("develop:category:basic", Develop, &[
            d(&[Key::Num1], ALT).placed().once_per_press(),
        ]);
        DEVELOP_CATEGORY_COLOR = b("develop:category:color", Develop, &[
            d(&[Key::Num2], ALT).placed().once_per_press(),
        ]);
        DEVELOP_CATEGORY_DETAIL = b("develop:category:detail", Develop, &[
            d(&[Key::Num3], ALT).placed().once_per_press(),
        ]);
        DEVELOP_CATEGORY_OPTICS = b("develop:category:optics", Develop, &[
            d(&[Key::Num4], ALT).placed().once_per_press(),
        ]);
        DEVELOP_CATEGORY_EFFECTS = b("develop:category:effects", Develop, &[
            d(&[Key::Num5], ALT).placed().once_per_press(),
        ]);
        DEVELOP_CATEGORY_PREV = b("develop:category:prev", Develop, &[
            d(&[Key::ArrowUp], ALT).once_per_press(),
        ]);
        DEVELOP_CATEGORY_NEXT = b("develop:category:next", Develop, &[
            d(&[Key::ArrowDown], ALT).once_per_press(),
        ]);
        DEVELOP_PRESETS = b("develop:presets", Develop, &[]);
        DEVELOP_LOOKS = b("develop:looks", Develop, &[]);
        DEVELOP_HISTORY = b("develop:history", Develop, &[]);
        // Develop's commands with no key by default, which run as automation
        // runs them once the user gives them one.
        AUTO_WHITE_BALANCE = b("auto_white_balance", Develop, &[]);
        CURVE_LINEAR = b("curve:linear", Develop, &[]);
        CURVE_MEDIUM_CONTRAST = b("curve:medium_contrast", Develop, &[]);
        CURVE_STRONG_CONTRAST = b("curve:strong_contrast", Develop, &[]);
        TREATMENT_BLACK_WHITE = b("treatment:bw", Develop, &[]);
        TREATMENT_COLOR = b("treatment:color", Develop, &[]);
        MIXER_HUE = b("mixer:hue", Develop, &[]);
        MIXER_SATURATION = b("mixer:sat", Develop, &[]);
        MIXER_LUMINANCE = b("mixer:lum", Develop, &[]);

        // The tools' keys (`Editor::crop_keys` and the rest).
        CROP_SWAP_ORIENTATION = b("crop:swap_orientation", Context::Tool(Tool::Crop), &[
            d(&[Key::X], NONE),
        ]);
        CROP_ASPECT_LOCK = b("crop:aspect_lock", Context::Tool(Tool::Crop), &[d(&[Key::A], NONE)]);
        CROP_NEXT_OVERLAY = b("crop:next_overlay", Context::Tool(Tool::Crop), &[
            d(&[Key::O], NONE),
        ]);
        CROP_TURN_OVERLAY = b("crop:turn_overlay", Context::Tool(Tool::Crop), &[
            d(&[Key::O], SHIFT),
        ]);
        // Shift feathers; Alt types other symbols.
        REMOVE_SMALLER = b("brush:smaller", Context::Tool(Tool::Remove), &[
            d(OPEN_BRACKETS, NONE).rejecting(ALT),
        ]).variant(SHIFT);
        REMOVE_LARGER = b("brush:larger", Context::Tool(Tool::Remove), &[
            d(CLOSE_BRACKETS, NONE).rejecting(ALT),
        ]).variant(SHIFT);
        REMOVE_NEW_SOURCE = b("remove:new_source", Context::Tool(Tool::Remove), &[
            d(SLASHES, NONE).rejecting(ALT),
        ]);
        REMOVE_DELETE = b("tool:delete", Context::Tool(Tool::Remove), &[d(DELETE_KEYS, NONE)]);
        REMOVE_HIDE_PINS = b("remove:hide_pins", Context::Tool(Tool::Remove), &[
            d(&[Key::H], NONE),
        ]);
        /// Not a quick Cmd+A, Select All, released within the frame.
        REMOVE_VISUALIZE = b("remove:visualize", Context::Tool(Tool::Remove), &[
            d(&[Key::A], NONE),
        ]);
        /// AI Retouch shares Spot Removal's keys; Enter sends what was painted.
        GENERATE_SEND = b("generate:send", Context::Tool(Tool::Remove), &[
            d(&[Key::Enter], NONE),
        ]);
        RED_EYE_DELETE = b("tool:delete", Context::Tool(Tool::RedEye), &[
            d(DELETE_KEYS, NONE).off_card(),
        ]);
        RED_EYE_SMALLER = b("brush:smaller", Context::Tool(Tool::RedEye), &[
            d(OPEN_BRACKETS, NONE).rejecting(ALT).off_card(),
        ]);
        RED_EYE_LARGER = b("brush:larger", Context::Tool(Tool::RedEye), &[
            d(CLOSE_BRACKETS, NONE).rejecting(ALT).off_card(),
        ]);
        MASK_SMALLER = b("brush:smaller", Context::Tool(Tool::Mask), &[
            d(OPEN_BRACKETS, NONE).rejecting(ALT).off_card(),
        ]).variant(SHIFT).guarded(NO_POPUP);
        MASK_LARGER = b("brush:larger", Context::Tool(Tool::Mask), &[
            d(CLOSE_BRACKETS, NONE).rejecting(ALT).off_card(),
        ]).variant(SHIFT).guarded(NO_POPUP);
        MASK_BACK = b("mask:back", Context::Tool(Tool::Mask), &[
            d(&[Key::Escape], NONE).off_card(),
        ]).guarded(NO_POPUP);
        MASK_OVERLAY = b("mask:overlay", Context::Tool(Tool::Mask), &[
            d(&[Key::O], NONE).off_card(),
        ]).guarded(NO_POPUP);
        MASK_INVERT = b("mask:invert", Context::Tool(Tool::Mask), &[]).guarded(NO_POPUP);
        MASK_SWITCH_BRUSH = b("mask:switch_brush", Context::Tool(Tool::Mask), &[
            d(SLASHES, NONE).rejecting(ALT).off_card(),
        ]).guarded(NO_POPUP);
        MASK_DELETE = b("tool:delete", Context::Tool(Tool::Mask), &[
            d(DELETE_KEYS, NONE).off_card(),
        ]).guarded(NO_POPUP);
        GUIDED_DELETE = b("tool:delete", Context::Tool(Tool::Guided), &[
            d(DELETE_KEYS, NONE).off_card(),
        ]);

        // The Basic panel's keys (`Editor::develop_key_steps`), by their place.
        // `.` and `,` refuse Shift and Alt; Shift steps `=` and `-` more, Alt less.
        BASIC_NEXT = b("basic:next", Develop, &[
            d(&[Key::Period], NONE).placed().rejecting(ALT_SHIFT),
        ]);
        BASIC_PREVIOUS = b("basic:previous", Develop, &[
            d(&[Key::Comma], NONE).placed().rejecting(ALT_SHIFT),
        ]);
        BASIC_INCREASE = b("basic:increase", Develop, &[
            d(&[Key::Equals, Key::Plus], NONE).placed(),
        ]).variant(ALT_SHIFT);
        BASIC_DECREASE = b("basic:decrease", Develop, &[d(&[Key::Minus], NONE).placed()])
            .variant(ALT_SHIFT);
    }

    /// The rating, flag and label keys, in the order a press is matched.
    pub static METADATA: [&Binding; 25] = [
        &FLAG_RAISE,
        &FLAG_LOWER,
        &RATING_0,
        &RATING_1,
        &RATING_2,
        &RATING_3,
        &RATING_4,
        &RATING_5,
        &LABEL_RED,
        &LABEL_YELLOW,
        &LABEL_GREEN,
        &LABEL_BLUE,
        &PICK,
        &UNFLAG,
        &REJECT,
        &TOGGLE_PICK,
        &RATING_LOWER,
        &RATING_RAISE,
        &SET_LABEL_RED,
        &SET_LABEL_YELLOW,
        &SET_LABEL_GREEN,
        &SET_LABEL_BLUE,
        &SET_LABEL_PURPLE,
        &SET_LABEL_NONE,
        &LABEL_PURPLE,
    ];

    /// Develop's commands with no key by default, run as automation runs them.
    pub static DEVELOP_ACTIONS: [&Binding; 9] = [
        &AUTO_WHITE_BALANCE,
        &CURVE_LINEAR,
        &CURVE_MEDIUM_CONTRAST,
        &CURVE_STRONG_CONTRAST,
        &TREATMENT_BLACK_WHITE,
        &TREATMENT_COLOR,
        &MIXER_HUE,
        &MIXER_SATURATION,
        &MIXER_LUMINANCE,
    ];

    /// The bindings with no key by default: Masking's at-once close, as
    /// Escape steps back, Merge to HDR (Lightroom's Ctrl+H hides the app on a
    /// Mac), and the commands only automation ran before the key map.
    #[cfg(any(test, feature = "test-support"))]
    pub fn keyless(binding: &Binding) -> bool {
        std::ptr::eq(binding, &CLOSE_MASKING)
            || std::ptr::eq(binding, &MASK_INVERT)
            || std::ptr::eq(binding, &NEW_LUMINANCE_RANGE_MASK)
            || std::ptr::eq(binding, &NEW_ENTIRE_IMAGE_MASK)
            || std::ptr::eq(binding, &NEW_OBJECT_MASK)
            || std::ptr::eq(binding, &NEW_SUBJECT_MASK)
            || std::ptr::eq(binding, &NEW_SKY_MASK)
            || std::ptr::eq(binding, &NEW_BACKGROUND_MASK)
            || std::ptr::eq(binding, &MERGE_HDR)
            || std::ptr::eq(binding, &HISTOGRAM)
            || std::ptr::eq(binding, &VECTORSCOPE)
            || std::ptr::eq(binding, &VECTORSCOPE_SAMPLE_POINTS)
            || std::ptr::eq(binding, &DEVELOP_PRESETS)
            || std::ptr::eq(binding, &DEVELOP_LOOKS)
            || std::ptr::eq(binding, &DEVELOP_HISTORY)
            || std::ptr::eq(binding, &MERGE_PANO)
            || METADATA
                .iter()
                .any(|b| std::ptr::eq(*b, binding) && b.defaults.is_empty())
            || DEVELOP_ACTIONS.iter().any(|b| std::ptr::eq(*b, binding))
    }
}

#[cfg(test)]
mod tests;
