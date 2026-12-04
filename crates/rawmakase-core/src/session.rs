//! A photo's edit while it is being edited: the recipe, the History of how it
//! came to be, and whether it still needs saving, kept consistent by the
//! session's operations, as RAWmakase's Develop keeps them.
use crate::Recipe;

/// Whether the control changing the recipe is still being moved: a drag, a
/// dial turn. A change made while it is held becomes one History step when
/// it is released.
pub use rawmakase_editing::Gesture;

/// A photo's edit while it is being edited: its [`Recipe`], the History of
/// how it came to be (Undo and Redo), and whether it has changes not yet
/// saved.
///
/// Every change goes through [`EditSession::edit`], with the library's
/// operations on the recipe it is given ([`Photo::set`](crate::Photo::set),
/// [`Photo::set_profile`](crate::Photo::set_profile), the curve's methods), so
/// what a change brings with it is the same as without a session. A change
/// made while a [`Gesture`] is held (a slider being dragged) is one History
/// step once it is released, as in Develop, and a change that changes
/// nothing is none.
///
/// Saving is the app's: where a recipe is kept (a file of its
/// [`Recipe::to_json`], a database) is its choice. A save is two calls around the write, so an edit made while
/// the recipe is written, on another thread, still needs saving afterwards:
/// [`EditSession::begin_save`] gives the recipe to write, and
/// [`EditSession::finish_save`] says how the write went.
///
/// ```
/// # use rawmakase_core::{EditSession, Gesture, Recipe};
/// # fn edit(recipe: Recipe) {
/// let mut session = EditSession::new(recipe);
/// session.edit(Gesture::Released, |r| { r.curve_mut().insert([0.25, 0.2]); });
/// assert!(session.has_unsaved_changes());
/// session.undo();
/// if let Some(save) = session.begin_save() {
///     let written: Result<(), String> = Ok(()); // write save.recipe() here
///     session.finish_save(save, written);
/// }
/// # }
/// ```
pub struct EditSession {
    session: rawmakase_editing::EditSession,
    /// The session's settings, as the library's type: every operation that
    /// changes the session's settings sets it again.
    recipe: Recipe,
}

/// A save begun with [`EditSession::begin_save`]: the recipe to write, given
/// back to [`EditSession::finish_save`] once it is written.
#[derive(Debug)]
pub struct Save {
    recipe: Recipe,
    ticket: rawmakase_editing::save_state::SaveTicket,
}

impl Save {
    /// The recipe as it was when the save began.
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }
}

/// Gesture identity owned by the embedded `rawmakase-core` library session.
const EMBEDDED_GESTURE: rawmakase_editing::GestureId = rawmakase_editing::GestureId::reserved(1);

impl EditSession {
    /// A session editing `recipe`, which needs no saving: as a photo opens
    /// with its stored edit, or with [`Photo::starting_recipe`](crate::Photo::starting_recipe).
    pub fn new(recipe: Recipe) -> Self {
        let mut session = rawmakase_editing::EditSession::default();
        session.open(rawmakase_editing::Opening {
            recipe: recipe.0.clone(),
            stored: rawmakase_editing::Stored::Nothing,
        });
        Self { session, recipe }
    }

    /// The recipe as it is now.
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }

    /// Changes the recipe with `change`, as one History step once `gesture`
    /// is released, and returns what `change` returns. A switched-off panel
    /// whose settings alone changed is turned back on, as the library's
    /// operations do.
    pub fn edit<T>(&mut self, gesture: Gesture, change: impl FnOnce(&mut Recipe) -> T) -> T {
        let out = change(&mut self.recipe);
        self.session
            .edit_gesture(EMBEDDED_GESTURE, None, |r| r.clone_from(&self.recipe.0));
        if gesture == Gesture::Released {
            self.session.finish_gesture();
        }
        self.changed();
        out
    }

    /// Ends a gesture still held as its History step, as when the control is
    /// let go without a last change.
    pub fn release(&mut self) {
        self.session.finish_gesture();
        self.changed();
    }

    /// Undoes the latest History step; a gesture still held ends as its step
    /// first. Returns whether there was one to undo.
    pub fn undo(&mut self) -> bool {
        let moved = self.session.undo();
        self.changed();
        moved
    }

    /// Redoes the step undone last; a gesture still held ends as its step
    /// first, which leaves nothing to redo. Returns whether there was one.
    pub fn redo(&mut self) -> bool {
        let moved = self.session.redo();
        self.changed();
        moved
    }

    /// Whether there is a step to undo: one made, or a gesture still held.
    pub fn can_undo(&self) -> bool {
        let history = self.session.history();
        history.can_undo() || history.in_gesture()
    }

    /// Whether there is a step undone to redo. A new change drops them.
    pub fn can_redo(&self) -> bool {
        self.session.history().can_redo() && !self.session.history().in_gesture()
    }

    /// Whether the recipe has changes not saved: since it was given to
    /// [`EditSession::new`], or since the last save that succeeded with
    /// nothing changed while it was written.
    pub fn has_unsaved_changes(&self) -> bool {
        self.session.save_state().needs_save()
    }

    /// Starts saving: the recipe to write, or `None` when there is nothing to
    /// save. A gesture still held goes on, and is written as it stands. A save
    /// begun while another is being written replaces it: only the newer one's
    /// result counts. Ordering the writes is the app's: one that may save to
    /// the same place again while a write is under way waits for it before
    /// beginning the next, or the older write may land last.
    #[must_use = "a save begun is finished with `finish_save`, or the recipe stays to be saved"]
    pub fn begin_save(&mut self) -> Option<Save> {
        let saving = self.session.begin_save()?;
        Some(Save {
            recipe: Recipe(saving.recipe),
            ticket: saving.ticket,
        })
    }

    /// Finishes `save` with how its write went: written, the recipe needs no
    /// saving unless it changed meanwhile; failed, it still does, and the
    /// error is kept. A save another has replaced, or one of another session,
    /// changes nothing; returns whether it counted.
    pub fn finish_save(&mut self, save: Save, result: std::result::Result<(), String>) -> bool {
        self.session.finish_save(save.ticket, result)
    }

    /// Why the last save failed, while the recipe still needs saving.
    pub fn save_error(&self) -> Option<&str> {
        self.session.save_state().message()
    }

    /// Takes what the session did to its settings into the recipe shown.
    fn changed(&mut self) {
        self.recipe.0.clone_from(self.session.recipe());
    }
}

impl std::fmt::Debug for EditSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditSession")
            .field("can_undo", &self.can_undo())
            .field("can_redo", &self.can_redo())
            .field("unsaved", &self.has_unsaved_changes())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> EditSession {
        EditSession::new(Recipe(Default::default()))
    }

    fn exposure(session: &EditSession) -> f32 {
        session.recipe().0.exposure
    }

    #[test]
    fn a_drag_is_one_step_once_released() {
        let mut s = session();
        assert!(!s.can_undo() && !s.has_unsaved_changes());
        s.edit(Gesture::Held, |r| r.0.exposure = 0.5);
        s.edit(Gesture::Held, |r| r.0.exposure = 1.);
        assert!(s.has_unsaved_changes());
        s.release();
        assert!(s.undo());
        assert_eq!(exposure(&s), 0.);
        assert!(!s.can_undo());
        assert!(s.redo());
        assert_eq!(exposure(&s), 1.);
        assert!(!s.can_redo());
    }

    #[test]
    fn undo_mid_drag_takes_the_drag_back() {
        let mut s = session();
        s.edit(Gesture::Held, |r| r.0.exposure = 0.5);
        assert!(s.can_undo());
        assert!(s.undo());
        assert_eq!(exposure(&s), 0.);
    }

    /// Saved mid-drag, the drag goes on and is still one step once released.
    #[test]
    fn a_save_mid_drag_leaves_the_drag_one_step() {
        let mut s = session();
        s.edit(Gesture::Held, |r| r.0.exposure = 0.5);
        let save = s.begin_save().unwrap();
        assert!(s.finish_save(save, Ok(())));
        s.edit(Gesture::Held, |r| r.0.exposure = 1.);
        s.release();
        assert!(s.undo());
        assert_eq!(exposure(&s), 0.);
    }

    #[test]
    fn redo_mid_drag_ends_the_drag_and_redoes_nothing() {
        let mut s = session();
        s.edit(Gesture::Released, |r| r.0.exposure = 1.);
        s.undo();
        s.edit(Gesture::Held, |r| r.0.exposure = 0.3);
        assert!(!s.redo());
        assert_eq!(exposure(&s), 0.3);
        assert!(s.undo());
        assert_eq!(exposure(&s), 0.);
    }

    #[test]
    fn a_change_of_nothing_is_no_step() {
        let mut s = session();
        s.edit(Gesture::Released, |r| r.0.exposure = 0.);
        assert!(!s.can_undo() && !s.has_unsaved_changes());
    }

    #[test]
    fn a_save_is_two_phases_around_the_write() {
        let mut s = session();
        assert!(s.begin_save().is_none());
        s.edit(Gesture::Released, |r| r.0.exposure = 1.);
        let save = s.begin_save().unwrap();
        assert_eq!(save.recipe().0.exposure, 1.);
        // Changed while the recipe was written: still to be saved.
        s.edit(Gesture::Released, |r| r.0.exposure = 2.);
        assert!(s.finish_save(save, Ok(())));
        assert!(s.has_unsaved_changes());
        let save = s.begin_save().unwrap();
        assert!(s.finish_save(save, Err("Disk full".into())));
        assert_eq!(s.save_error(), Some("Disk full"));
        assert!(s.has_unsaved_changes());
        // Two saves at once: the first one's result no longer counts.
        let first = s.begin_save().unwrap();
        let second = s.begin_save().unwrap();
        assert!(!s.finish_save(first, Ok(())));
        assert!(s.has_unsaved_changes());
        assert!(s.finish_save(second, Ok(())));
        assert!(!s.has_unsaved_changes());
        assert_eq!(s.save_error(), None);
        // An undo is a change to save.
        s.undo();
        assert!(s.has_unsaved_changes());
    }
}
