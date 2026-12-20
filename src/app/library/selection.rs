//! Grid and Loupe keyboard and pointer selection adapters.
use super::quick::QuickKey;
pub(super) use super::selection_state::{Mark, Selection, Step};
use super::{DeleteKey, LibraryCore, LibraryHost, LibraryUi, StackAction};
use crate::app::shell::commands::registry::bindings as b;
use crate::app::shell::frame_keys::FrameKeys;
use crate::app::shell::keymap::{Binding, Mods, Press};
use crate::catalog::PhotoId;
use eframe::egui;
use std::ops::DerefMut;

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// A click on a thumbnail: Cmd toggles it, Shift selects the range from
    /// the anchor (Cmd+Shift adds the range), and a plain click selects it
    /// alone, unless it is already selected, when it only becomes active.
    pub(super) fn click(&mut self, id: PhotoId, modifiers: egui::Modifiers) {
        self.click_mods(id, modifiers.shift, modifiers.command);
    }
    /// The Grid's selection keys: Cmd+A, Cmd+D, `/`, arrows, Page Up and Page
    /// Down, Home and End;
    /// in the Loupe, moving and its own zoom.
    pub(in crate::app) fn selection_keys(&mut self, ctx: &egui::Context) {
        // A menu or popup takes the keys first, Escape above all.
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        let keys = FrameKeys::of(ctx);
        let presses = keys.presses();
        // Cmd+L turns the filter bar off and on, in the grid and the Loupe,
        // and from the Search field too.
        for press in &presses {
            if keys.is(press, &b::FILTERS) {
                keys.take_press(press);
                self.toggle_filters()
            }
            if keys.is(press, &b::NEW_COLLECTION) {
                keys.take_press(press);
                self.ask_create_collection(false, None);
            }
        }
        if ctx.text_edit_focused() {
            return;
        }
        if self.people_open() {
            self.people_keys(&keys);
            return;
        }
        if self.survey_open() {
            self.survey_keys(&keys, &presses);
        } else if self.compare_open() {
            self.compare_keys(&keys, &presses);
        } else if self.loupe_open() {
            self.loupe_keys(&keys, &presses);
        } else {
            self.grid_keys(&keys, &presses);
        }
    }
    fn grid_keys(&mut self, keys: &FrameKeys, presses: &[Press]) {
        let columns = self.grid_columns.max(1) as isize;
        let page = self.grid_page_rows.max(1) as isize;
        for press in presses {
            // Shift extends the selection.
            let shift = press.mods.contains(Mods::SHIFT);
            // Space opens the Loupe too, as in Lightroom; it is read in place
            // (`rules::FIXED_KEYS`), so no command takes it here.
            if keys.is(press, &b::GRID_LOUPE) || keys.is_space(press) {
                self.open_loupe()
            } else if keys.is(press, &b::GRID_COMPARE) {
                self.open_compare()
            } else if keys.is(press, &b::GRID_SURVEY) {
                self.open_survey()
            } else if keys.is(press, &b::GRID_CELL_STYLE) {
                self.ui.cell_style = self.ui.cell_style.next()
            } else if let Some(command) = quick_command(keys, press, &QUICK_GRID) {
                // The grid applies B to every selected photo, once per press.
                let ids = self.selected_ids();
                self.quick_key(command, ids)
            } else if let Some(command) = delete_command(keys, press, &DELETE_GRID) {
                // Once per press: a held Delete must not ask again.
                let ids = self.selected_ids();
                self.delete_command(command, ids)
            } else if keys.is(press, &b::GRID_RENAME) {
                let ids = self.selected_ids();
                self.request_rename(ids)
            } else if let Some(action) = stack_command(keys, press, &STACK_GRID) {
                // Lightroom's stacks: Cmd+G groups, Cmd+Shift+G unstacks,
                // S collapses or expands and Shift+S moves to the top.
                let ids = self.selected_ids();
                self.stack_key(action, ids)
            } else if keys.is(press, &b::GRID_SELECT_ALL) {
                self.select_all()
            } else if keys.is(press, &b::GRID_SELECT_NONE) {
                self.select(None)
            } else if keys.is(press, &b::GRID_DESELECT_ACTIVE) {
                self.deselect_active()
            } else if keys.is(press, &b::GRID_SELECT_FLAGGED) {
                self.select_flagged()
            } else if keys.is(press, &b::GRID_PREVIOUS) {
                self.step(Step::By(-1), shift)
            } else if keys.is(press, &b::GRID_NEXT) {
                self.step(Step::By(1), shift)
            } else if keys.is(press, &b::GRID_ROW_UP) {
                self.step(Step::By(-columns), shift)
            } else if keys.is(press, &b::GRID_ROW_DOWN) {
                self.step(Step::By(columns), shift)
            } else if keys.is(press, &b::GRID_PAGE_UP) {
                self.step(Step::Rows(-page), shift)
            } else if keys.is(press, &b::GRID_PAGE_DOWN) {
                self.step(Step::Rows(page), shift)
            } else if keys.is(press, &b::GRID_FIRST) {
                self.step(Step::Home, shift)
            } else if keys.is(press, &b::GRID_LAST) {
                self.step(Step::End, shift)
            } else {
                continue;
            }
            keys.take_press(press);
        }
    }
    /// The Loupe moves one photo at a time; the editor handles its zoom,
    /// as in Develop.
    fn loupe_keys(&mut self, keys: &FrameKeys, presses: &[Press]) {
        for press in presses {
            // Shift extends the selection, as in the grid.
            let shift = press.mods.contains(Mods::SHIFT);
            if keys.is(press, &b::LOUPE_PREVIOUS) {
                self.step(Step::By(-1), shift)
            } else if keys.is(press, &b::LOUPE_NEXT) {
                self.step(Step::By(1), shift)
            } else if keys.is(press, &b::LOUPE_FIRST) {
                self.step(Step::Home, shift)
            } else if keys.is(press, &b::LOUPE_LAST) {
                self.step(Step::End, shift)
            } else if keys.is(press, &b::LOUPE_CLOSE) {
                self.close_loupe()
            } else if let Some(command) = delete_command(keys, press, &DELETE_LOUPE) {
                // Once per press, for the selection, as in the grid and Develop.
                let ids = self.selected_ids();
                self.delete_command(command, ids)
            } else if keys.is(press, &b::LOUPE_RENAME) {
                let ids = self.selection.active.into_iter().collect();
                self.request_rename(ids)
            } else if keys.is(press, &b::LOUPE_COMPARE) {
                self.open_compare()
            } else if keys.is(press, &b::LOUPE_SURVEY) {
                self.open_survey()
            } else if let Some(command) = quick_command(keys, press, &QUICK_LOUPE) {
                // The Loupe applies B to the photo shown, once per press.
                let ids = self.selection.active.into_iter().collect();
                self.quick_key(command, ids)
            } else if keys.is(press, &b::LOUPE_INFO) {
                // Once per press: a held I must not flicker through them.
                self.cycle_loupe_info()
            } else if let Some(action) = stack_command(keys, press, &STACK_LOUPE) {
                // As in the grid: S collapses or expands the photo's stack
                // and Shift+S moves it to the top.
                let ids = self.selection.active.into_iter().collect();
                self.stack_key(action, ids)
            } else {
                continue;
            }
            keys.take_press(press);
        }
    }
}

/// Each view's Quick Collection bindings, with what they do.
pub(super) type QuickBindings = [(&'static Binding, QuickKey); 4];
pub(super) static QUICK_GRID: QuickBindings = [
    (&b::GRID_QUICK_TOGGLE, QuickKey::Toggle),
    (&b::GRID_QUICK_SHOW, QuickKey::Show),
    (&b::GRID_QUICK_CLEAR, QuickKey::Clear),
    (&b::GRID_QUICK_SAVE, QuickKey::Save),
];
static QUICK_LOUPE: QuickBindings = [
    (&b::LOUPE_QUICK_TOGGLE, QuickKey::Toggle),
    (&b::LOUPE_QUICK_SHOW, QuickKey::Show),
    (&b::LOUPE_QUICK_CLEAR, QuickKey::Clear),
    (&b::LOUPE_QUICK_SAVE, QuickKey::Save),
];
pub(super) static QUICK_COMPARE: QuickBindings = [
    (&b::COMPARE_QUICK_TOGGLE, QuickKey::Toggle),
    (&b::COMPARE_QUICK_SHOW, QuickKey::Show),
    (&b::COMPARE_QUICK_CLEAR, QuickKey::Clear),
    (&b::COMPARE_QUICK_SAVE, QuickKey::Save),
];
pub(super) static QUICK_SURVEY: QuickBindings = [
    (&b::SURVEY_QUICK_TOGGLE, QuickKey::Toggle),
    (&b::SURVEY_QUICK_SHOW, QuickKey::Show),
    (&b::SURVEY_QUICK_CLEAR, QuickKey::Clear),
    (&b::SURVEY_QUICK_SAVE, QuickKey::Save),
];
/// The Quick Collection command of the first of `bindings` `press` runs.
pub(super) fn quick_command(
    keys: &FrameKeys,
    press: &Press,
    bindings: &QuickBindings,
) -> Option<QuickKey> {
    bindings
        .iter()
        .find(|(binding, _)| keys.is(press, binding))
        .map(|(_, command)| *command)
}

static DELETE_GRID: [(&Binding, DeleteKey); 4] = [
    (&b::GRID_DELETE, DeleteKey::Delete),
    (&b::GRID_REMOVE_FROM_CATALOG, DeleteKey::Remove),
    (&b::GRID_DELETE_REJECTED, DeleteKey::DeleteRejected),
    (&b::GRID_TRASH, DeleteKey::Trash),
];
static DELETE_LOUPE: [(&Binding, DeleteKey); 4] = [
    (&b::LOUPE_DELETE, DeleteKey::Delete),
    (&b::LOUPE_REMOVE_FROM_CATALOG, DeleteKey::Remove),
    (&b::LOUPE_DELETE_REJECTED, DeleteKey::DeleteRejected),
    (&b::LOUPE_TRASH, DeleteKey::Trash),
];
fn delete_command(
    keys: &FrameKeys,
    press: &Press,
    bindings: &[(&'static Binding, DeleteKey); 4],
) -> Option<DeleteKey> {
    bindings
        .iter()
        .find(|(binding, _)| keys.is(press, binding))
        .map(|(_, command)| *command)
}

static STACK_GRID: [(&Binding, StackAction); 4] = [
    (&b::STACK_GROUP, StackAction::Group),
    (&b::STACK_UNSTACK, StackAction::Unstack),
    (&b::GRID_STACK_TOGGLE, StackAction::Toggle),
    (&b::GRID_STACK_TO_TOP, StackAction::MoveToTop),
];
static STACK_LOUPE: [(&Binding, StackAction); 2] = [
    (&b::LOUPE_STACK_TOGGLE, StackAction::Toggle),
    (&b::LOUPE_STACK_TO_TOP, StackAction::MoveToTop),
];
fn stack_command(
    keys: &FrameKeys,
    press: &Press,
    bindings: &[(&'static Binding, StackAction)],
) -> Option<StackAction> {
    bindings
        .iter()
        .find(|(binding, _)| keys.is(press, binding))
        .map(|(_, action)| *action)
}

#[cfg(test)]
mod forget_tests {
    use super::*;

    #[test]
    fn forgetting_the_active_photo_keeps_a_surviving_one_active() {
        let [a, b, gone] = [PhotoId(1), PhotoId(2), PhotoId(3)];
        let mut s = Selection {
            active: Some(gone),
            selected: [a, b, gone].into(),
            anchor: Some(gone),
        };
        s.forget_photo(gone);
        assert_eq!(s.active, Some(a));
        assert_eq!(s.anchor, Some(a));
        assert_eq!(s.selected, [a, b].into());
        let mut alone = Selection {
            active: Some(gone),
            selected: [gone].into(),
            anchor: Some(gone),
        };
        alone.forget_photo(gone);
        assert_eq!((alone.active, alone.anchor), (None, None));
        assert!(alone.selected.is_empty());
    }
}
