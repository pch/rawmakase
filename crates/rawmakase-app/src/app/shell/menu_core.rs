//! Headless macOS/desktop menu shortcut resolution and menu availability state
//! shared by `egui` (`native_menu.rs`) and native macOS (`NSMenu`).
use crate::app::core::AppCore;
use crate::app::shell::keymap::{
    Chord, Default as KeyDefault, Effective, Live, Mods, Press, conflicts,
};
use crate::platform::menu::{Action, KeyEquivalent};
use crate::session::{Module, WorkspacePanel};

/// The key map's command a menu item runs, whose keys it shows. The Edit
/// menu's text keys, Close Window and the items that are no key map command
/// keep the keys `platform::menu` gives them.
pub fn command_of(action: Action) -> Option<&'static str> {
    Some(match action {
        _ if action.fixed_key() => return None,
        Action::Preferences => "preferences",
        Action::ImportPhotos => "import_photos",
        Action::Export => "export_dialog",
        Action::EditIn => "edit_in",
        Action::Library => "library",
        Action::Develop => "develop",
        Action::Sidebar => "panels:left",
        Action::Inspector => "panels:right",
        Action::Filmstrip => "panels:filmstrip",
        Action::Histogram => "histogram",
        Action::Vectorscope => "vectorscope",
        Action::LightsOut => "lights_out",
        Action::Shortcuts => "shortcuts",
        _ => return None,
    })
}

/// Every menu item whose key follows the key map.
pub const KEYED: [Action; 13] = [
    Action::Preferences,
    Action::ImportPhotos,
    Action::Export,
    Action::EditIn,
    Action::Library,
    Action::Develop,
    Action::Sidebar,
    Action::Inspector,
    Action::Filmstrip,
    Action::Histogram,
    Action::Vectorscope,
    Action::LightsOut,
    Action::Shortcuts,
];

/// The chord `action`'s item shows in `map`, on a Mac (`macos`) or elsewhere:
/// the first chord with Cmd that every binding of its command has, in every
/// context it has one in, and that no other binding shares.
pub fn menu_chord(map: &Effective, action: Action, macos: bool) -> Option<Chord> {
    let id = command_of(action)?;
    let bindings = map.bindings_of(id);
    let chords: Vec<Vec<(KeyDefault, Chord)>> = bindings
        .iter()
        .map(|b| {
            map.defaults_of(b)
                .iter()
                .filter(|d| d.exists_on(macos))
                .flat_map(|d| d.chords().map(move |c| (*d, c)))
                .collect()
        })
        .collect();
    chords
        .first()?
        .iter()
        .map(|(_, c)| *c)
        .filter(|c| c.mods.contains(Mods::CMD))
        .find(|c| {
            bindings.iter().zip(&chords).all(|(binding, own)| {
                own.iter()
                    .any(|(d, o)| o == c && !conflicts::shared(map, binding, d, *c, macos))
            })
        })
}

/// Whether `action`'s item has a key in `map` that differs from its default
/// native menu key equivalent.
pub fn reassigned(map: &Effective, action: Action) -> bool {
    menu_chord(map, action, true)
        .and_then(Chord::key_equivalent)
        .is_some_and(|k| Some(k) != action.native_key_equivalent())
}

/// Frontend-owned context flags supplied to [`AppCore::menu_state_core`].
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuContext {
    pub text_focused: bool,
    pub workspace_modal: bool,
    pub onboarding_visible: bool,
    pub can_undo_extra: bool,
    pub can_redo_extra: bool,
    pub histogram_shown: bool,
    pub vectorscope_shown: bool,
    pub fullscreen: bool,
}

impl AppCore {
    /// Each keyed menu item's key equivalent in the active key map.
    pub fn menu_keys_core(&self) -> Vec<(Action, Option<KeyEquivalent>)> {
        let map = self.keymap.effective();
        KEYED
            .iter()
            .map(|a| {
                (
                    *a,
                    menu_chord(&map, *a, true).and_then(Chord::key_equivalent),
                )
            })
            .collect()
    }

    /// Whether the active module shows `panel`, respecting whole-window chrome
    /// hiding (`F`).
    pub fn panel_shown_core(&self, panel: WorkspacePanel) -> bool {
        self.chrome.shown(self.module) && self.panels.of(self.module).shown(panel)
    }

    /// Computes `(enabled, checked)` for menu item `action` against core state
    /// and frontend `ctx`. When `live` is provided, reassigned menu keys also
    /// respect live binding availability per `docs/shortcuts.md`.
    pub fn menu_state_core(
        &self,
        action: Action,
        ctx: MenuContext,
        live: Option<&Live>,
    ) -> (bool, bool) {
        let free =
            !self.activity.is_busy() && !ctx.workspace_modal && !self.close.is_confirming_work();
        let text = ctx.text_focused;
        let library = self.library.is_some();
        let selected = self.library.as_ref().and_then(|l| l.selected()).is_some();
        let workspace = free && library && !ctx.onboarding_visible;
        let enabled = match action {
            Action::Close | Action::Fullscreen => true,
            Action::ReportIssue => !ctx.workspace_modal && !self.close.is_confirming_work(),
            Action::Cut | Action::Copy | Action::Paste => text && !self.activity.is_busy(),
            Action::Undo | Action::Redo if text => !self.activity.is_busy(),
            Action::SelectAll if text => !self.activity.is_busy(),
            Action::Undo => free && (ctx.can_undo_extra || self.can_undo_core()),
            Action::Redo => free && (ctx.can_redo_extra || self.can_redo_core()),
            Action::Preferences | Action::NewCatalog | Action::OpenCatalog | Action::Shortcuts => {
                free
            }
            Action::AddFolder | Action::ImportPhotos => free && library,
            Action::Export | Action::EditIn | Action::Develop => workspace && selected,
            Action::SelectAll => workspace,
            Action::MergeHdr | Action::MergePano => {
                workspace
                    && self
                        .library
                        .as_ref()
                        .is_some_and(|l| l.selected_ids().len() > 1)
            }
            Action::AutoStack => {
                workspace
                    && self.module == Module::Library
                    && self.library.as_ref().is_some_and(|l| l.shows_stacks())
            }
            Action::Library
            | Action::Sidebar
            | Action::Inspector
            | Action::Filmstrip
            | Action::LightsOut => workspace,
            Action::Histogram | Action::Vectorscope => {
                free && self.module == Module::Develop && !ctx.onboarding_visible
            }
        };
        let enabled = if let Some(live) = live {
            let map = self.keymap.effective();
            let keyed = command_of(action).filter(|_| reassigned(&map, action));
            enabled && keyed.is_none_or(|id| map.bindings_of(id).iter().any(|b| live.runs(b)))
        } else {
            enabled
        };
        let checked = match action {
            Action::Library => self.module == Module::Library && !ctx.onboarding_visible,
            Action::Develop => self.module == Module::Develop && !ctx.onboarding_visible,
            Action::Sidebar => self.panel_shown_core(WorkspacePanel::Left),
            Action::Inspector => self.panel_shown_core(WorkspacePanel::Right),
            Action::Filmstrip => self.panel_shown_core(WorkspacePanel::Filmstrip),
            Action::Histogram => ctx.histogram_shown,
            Action::Vectorscope => ctx.vectorscope_shown,
            Action::LightsOut => self.lights != crate::app::shell::lights_state::Lights::On,
            Action::Fullscreen => ctx.fullscreen,
            _ => false,
        };
        (enabled, checked)
    }

    /// Headless key-press lookup against the active keymap, respecting
    /// `text_focused` and active guards so plain keys never steal input from a
    /// focused text field.
    pub fn resolve_key_command(&self, press: Press, text_focused: bool) -> Option<&'static str> {
        use crate::app::shell::keymap::{Context, Guards, matches_any};
        let mut guards = Guards::NONE;
        if text_focused {
            guards = guards.with(Guards::TYPING);
        }
        if self.activity.is_busy() {
            guards = guards.with(Guards::BUSY);
        }
        if self.close.is_asking_to_quit() || self.close.is_confirming_work() {
            guards = guards.with(Guards::MODAL);
        }
        let mut contexts = vec![Context::Everywhere];
        match self.module {
            Module::Library => {
                contexts.push(Context::Library);
                if let Some(library) = &self.library {
                    contexts.push(if library.survey_open() {
                        Context::Survey
                    } else if library.compare_open() {
                        Context::Compare
                    } else if library.loupe_open() {
                        Context::Loupe
                    } else {
                        Context::Grid
                    });
                    if library.loupe_open() {
                        contexts.push(Context::LoupeZoom);
                    }
                }
            }
            Module::Develop => {
                contexts.push(Context::Develop);
                contexts.push(Context::LoupeZoom);
            }
        }
        let live = Live::new(contexts).during(guards);
        let map = self.keymap.effective();
        for binding in map.bindings() {
            if !live.runs(binding) {
                continue;
            }
            let defaults = map.defaults_of(binding);
            if matches_any(&defaults, &press, binding.variants) {
                return Some(binding.command);
            }
        }
        None
    }
}
