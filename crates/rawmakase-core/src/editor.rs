//! The editor an app holds for the photo it shows: the photo, its decode, its
//! edit session and the renders of what is shown, with the order between
//! photos that every editor needs and each front end got wrong once on its
//! own: an open superseded by a later one, edits and saves that name the
//! photo they were made for, saves that land in the order they were taken,
//! and a photo left with its edit handed back rather than dropped.
//!
//! The app keeps what is its own: its threads (the render thread runs
//! [`Renders::run`]; opens and saves run where the app puts them), where an
//! edit is stored, its preferences, export, and what is on screen.
use crate::render_loop::{RenderJob, RenderLoop, Rendered};
use crate::{
    Cancel, Context, Defaults, EditSession, Error, ErrorKind, Gesture, Image, Parameter, Photo,
    Recipe, Result, View,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Names a photo from the moment the app asks for it ([`Editor::ask`]).
/// Each key is newer than the ones before it, in the order they were asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhotoKey(u64);

impl PhotoKey {
    /// The key as a number, for a binding to carry.
    pub fn get(self) -> u64 {
        self.0
    }
    /// The key a binding carried as [`PhotoKey::get`].
    pub fn from_u64(key: u64) -> Self {
        Self(key)
    }
}

/// The photo an editor shows, its decode, its edit session and the renders of
/// what is shown; the order of opens and saves between photos. `Send` and
/// `Sync`; a clone is the same editor. The last one dropped ends
/// [`Renders::run`].
///
/// Every call about a photo names it by its [`PhotoKey`]: one naming a photo
/// that is no longer shown is refused as [`ErrorKind::NotOpen`] and changes
/// nothing, as a slider moved on a photo just replaced. An interface drops
/// that refusal without a word.
///
/// Dropping the last `Editor` drops the photo shown with its edit: an app
/// closes it first ([`Editor::close`]) to save what is unsaved.
///
/// ```no_run
/// # use rawmakase_core::{Context, Editor, Gesture, Parameter, RawDefaults, View, Rendered};
/// # fn app(ctx: &Context) -> rawmakase_core::Result<()> {
/// let (editor, mut renders) = Editor::new(ctx);
/// std::thread::spawn(move || {
///     renders.run(|rendered| {
///         if let Rendered::Frame { tag, frame, .. } = rendered {
///             // Show `frame` unless a newer revision is already shown.
///             # let _ = (tag, frame);
///         }
///     })
/// });
/// editor.set_view(View::Fit(2048));
/// let defaults = ctx.raw_defaults(&RawDefaults::default());
/// let key = editor.ask(); // where the user chose the photo
/// let opened = editor.open(key, "photo.dng", &defaults, None)?; // off the interface's thread
/// let edited = editor.edit(opened.key, Gesture::Released, |photo, recipe| {
///     photo.set(recipe, Parameter::Exposure, 0.5)
/// })?;
/// edited.value?; // a frame of `edited.revision` or later shows it
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Editor {
    shared: Arc<Shared>,
}

/// The editor's render loop, for the one render thread the app gives it.
pub struct Renders {
    renders: RenderLoop,
    ctx: Context,
}

impl Renders {
    /// Renders what the editor submits until the last [`Editor`] is dropped,
    /// calling `rendered` with each frame or failure, on this thread. A
    /// frame's `tag` is the revision the change that asked for it returned.
    ///
    /// A panic in `rendered` unwinds out of this call; the app may catch it
    /// and call `run` again. The render the panic interrupted is not done
    /// again: the next change renders.
    pub fn run(&mut self, rendered: impl FnMut(Rendered)) {
        self.renders.run(&self.ctx, rendered);
    }
}

/// What [`Editor::edit`] gives back: what the change returned, and the
/// revision of the frames that show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edited<T> {
    /// What the change returned.
    pub value: T,
    /// The revision its frames carry.
    pub revision: u64,
}

/// A photo the editor opened ([`Editor::open`]).
#[derive(Debug)]
#[non_exhaustive]
pub struct Opened {
    /// The photo, as it was asked for.
    pub key: PhotoKey,
    /// The revision of its first frame: a frame of a lower revision is of the
    /// photo before.
    pub revision: u64,
    /// Why the raw defaults chosen for it could not be used, and what it
    /// started from instead ([`Started::note`](crate::Started::note)).
    pub note: Option<String>,
    /// The photo it took the place of, with its edit, to save if it has
    /// changes the app hasn't saved.
    pub replaced: Option<Closed>,
}

/// A photo the editor let go of, with its edit as it was then: a gesture
/// still held ended as its step, and no save under way.
///
/// Its edit is the app's to save ([`Closed::save`]). The editor orders its own
/// saves, not this one: a photo opened again must not read its stored edit
/// before this save has written it, or it opens behind its own edit.
#[non_exhaustive]
pub struct Closed {
    /// The photo as it was asked for.
    pub key: PhotoKey,
    /// The photo.
    pub photo: Arc<Photo>,
    /// Its edit, with its History and whether it has changes not yet saved.
    pub session: EditSession,
}

impl Closed {
    /// Saves the edit with `write` (to the app's store) when it has changes
    /// not yet saved; nothing is written otherwise, unlike [`Editor::save`],
    /// which writes when asked. The session finishes the save with the
    /// outcome, and a failure is kept as its
    /// [`save_error`](EditSession::save_error).
    pub fn save<E: std::fmt::Display>(
        &mut self,
        write: impl FnOnce(&Recipe) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let Some(save) = self.session.begin_save() else {
            return Ok(());
        };
        let written = write(save.recipe());
        let result = written.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"));
        self.session.finish_save(save, result);
        written
    }
}

impl std::fmt::Debug for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Closed")
            .field("key", &self.key)
            .field("photo", &self.photo)
            .field("unsaved", &self.session.has_unsaved_changes())
            .finish_non_exhaustive()
    }
}

/// A photo and its recipe as [`Editor::snapshot`] took them, for work that
/// runs later (an export, a preset): what is opened or changed meanwhile
/// doesn't reach it.
#[derive(Clone, Debug)]
pub struct Snapshot {
    photo: Arc<Photo>,
    image: Image,
    recipe: Recipe,
}

impl Snapshot {
    /// The photo's full decode, for work that measures the photo (Auto, a
    /// preset that measures it) off the editor's lock. Its result is set with
    /// [`Editor::edit`] only if the recipe is still the snapshot's, so an
    /// edit made meanwhile isn't overwritten. The snapshot keeps the decode
    /// alive until it is dropped (hundreds of megabytes for a large photo),
    /// even after the photo is replaced.
    pub fn image(&self) -> &Image {
        &self.image
    }
    /// The photo.
    pub fn photo(&self) -> &Arc<Photo> {
        &self.photo
    }
    /// Its recipe when the snapshot was taken.
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }
}

/// The photo shown, as [`Editor::read`] gives it, under the editor's lock.
pub struct Current<'a> {
    document: &'a Document,
}

impl Current<'_> {
    /// The photo as it was asked for.
    pub fn key(&self) -> PhotoKey {
        self.document.key
    }
    /// The photo.
    pub fn photo(&self) -> &Arc<Photo> {
        &self.document.photo
    }
    /// Its full decode.
    pub fn image(&self) -> &Image {
        &self.document.image
    }
    /// Its edit: the recipe, its History and whether it has changes not yet
    /// saved.
    pub fn session(&self) -> &EditSession {
        &self.document.session
    }
    /// What the photo starts from without an edit, which
    /// [`Editor::reset`] sets a parameter back to.
    pub fn starting_recipe(&self) -> &Recipe {
        &self.document.start
    }
}

struct Document {
    key: PhotoKey,
    photo: Arc<Photo>,
    image: Image,
    session: EditSession,
    start: Recipe,
}

impl Document {
    /// Lets go of the photo: a held gesture ends as its step.
    fn close(mut self) -> Closed {
        self.session.release();
        Closed {
            key: self.key,
            photo: self.photo,
            session: self.session,
        }
    }
}

struct State {
    document: Option<Document>,
    view: Option<View>,
    /// The flag of the renders of the current photo and view.
    renders: Arc<AtomicBool>,
    /// The revision the last submit carried.
    revision: u64,
    /// The key last asked for, and the flag that cancels its open.
    asked: Option<(PhotoKey, Arc<AtomicBool>)>,
    /// The last key issued.
    keys: u64,
}

impl State {
    /// Stops the renders made for the photo and view that are going away, and
    /// gives the next ones a flag of their own.
    fn retire_renders(&mut self) {
        self.renders.store(true, Ordering::Relaxed);
        self.renders = Arc::default();
    }
    /// The photo `key` names, while it is the one shown.
    fn document(&mut self, key: PhotoKey) -> Result<&mut Document> {
        match &mut self.document {
            Some(document) if document.key == key => Ok(document),
            _ => Err(not_open(key)),
        }
    }
}

struct Shared {
    ctx: Context,
    state: Mutex<State>,
    /// Held through each save, from its snapshot to its result, and through a
    /// photo taking another's place: writes land in the order their recipes
    /// were taken, and a photo is never let go of in the middle of a write.
    /// Taken before `state` when both are held.
    saves: Mutex<()>,
    renders: RenderLoop,
}

/// The render thread ends after the render it is in; nothing waits for it.
impl Drop for Shared {
    fn drop(&mut self) {
        self.renders.close();
    }
}

fn not_open(key: PhotoKey) -> Error {
    Error::new(
        ErrorKind::NotOpen,
        format!("photo {} is no longer the one open", key.0),
    )
}

/// A lock that a panic in an app's closure left poisoned is taken anyway: the
/// state it guards is kept consistent by the editor, not by the closure.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Editor {
    /// An editor with no photo and no view, over `ctx`, and the loop its
    /// render thread runs.
    pub fn new(ctx: &Context) -> (Editor, Renders) {
        let renders = RenderLoop::new();
        let editor = Editor {
            shared: Arc::new(Shared {
                ctx: ctx.clone(),
                state: Mutex::new(State {
                    document: None,
                    view: None,
                    renders: Arc::default(),
                    revision: 0,
                    asked: None,
                    keys: 0,
                }),
                saves: Mutex::default(),
                renders: renders.clone(),
            }),
        };
        let renders = Renders {
            renders,
            ctx: ctx.clone(),
        };
        (editor, renders)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared.state)
    }

    /// Names the photo about to be opened. Cheap: call it where the user asks
    /// for a photo, so that opens are ordered as they were asked, however
    /// their threads reach [`Editor::open`]. An open still under way is
    /// superseded now, and its decode cancelled: an app that gives up an open
    /// (the user went back) asks for a key it never opens.
    pub fn ask(&self) -> PhotoKey {
        let mut state = self.state();
        state.keys += 1;
        let key = PhotoKey(state.keys);
        if let Some((_, cancel)) = state.asked.replace((key, Arc::default())) {
            cancel.store(true, Ordering::Relaxed);
        }
        key
    }

    /// Opens and fully decodes the photo at `path` as photo `asked`, starting
    /// from `edit` (the edit the app stored for it) or, without one, from
    /// what `defaults` choose for it, and makes it the photo shown. Slow (the
    /// whole decode): call it off the interface's thread.
    ///
    /// The photo shown stays, and keeps rendering, until this one is
    /// decoded. A photo asked for later supersedes this one, failed or not:
    /// it is [`ErrorKind::Cancelled`], and nothing changes. A failed open
    /// changes nothing either. The photo it replaces is handed back, with its
    /// edit, in [`Opened::replaced`]; it is let go of between saves, never in
    /// the middle of one.
    pub fn open(
        &self,
        asked: PhotoKey,
        path: impl AsRef<Path>,
        defaults: &Defaults,
        edit: Option<Recipe>,
    ) -> Result<Opened> {
        let superseded = || {
            Error::new(
                ErrorKind::Cancelled,
                format!("photo {} was superseded by another", asked.0),
            )
        };
        let cancel = match &self.state().asked {
            Some((key, cancel)) if *key == asked => cancel.clone(),
            _ => return Err(superseded()),
        };
        let loaded = (|| {
            let ctx = &self.shared.ctx;
            let photo = ctx.open(path, Cancel::new(&cancel))?;
            let image = photo.decode(crate::Decode::Full, Cancel::new(&cancel))?;
            let started = photo.starting_recipe(defaults)?;
            Ok::<_, Error>((photo, image, started))
        })();
        let current = |state: &State| matches!(&state.asked, Some((key, _)) if *key == asked);
        // Superseded or failed: said at once, without waiting for a save.
        if !current(&self.state()) {
            return Err(superseded());
        }
        let (photo, image, started) = loaded?;
        let _ordered = lock(&self.shared.saves);
        let mut state = self.state();
        if !current(&state) {
            return Err(superseded());
        }
        let recipe = edit.unwrap_or_else(|| started.recipe.clone());
        state.retire_renders();
        let replaced = state.document.replace(Document {
            key: asked,
            photo: Arc::new(photo),
            image,
            session: EditSession::new(recipe),
            start: started.recipe,
        });
        state.asked = None;
        let revision = self.submit(&mut state);
        Ok(Opened {
            key: asked,
            revision,
            note: started.note,
            replaced: replaced.map(Document::close),
        })
    }

    /// Lets go of photo `key` and hands back its edit, as when the app goes
    /// to a screen without a photo. Waits for a save under way, so it belongs
    /// off the interface's thread.
    pub fn close(&self, key: PhotoKey) -> Result<Closed> {
        let _ordered = lock(&self.shared.saves);
        let mut state = self.state();
        state.document(key)?;
        state.retire_renders();
        Ok(state.document.take().expect("checked above").close())
    }

    /// What of the photo is shown. Nothing renders before the first view; the
    /// same view again does nothing; another cancels the renders of the old
    /// one. A view that changes continuously (a window being resized, a region
    /// panned at 100%) cancels every render, and nothing shows while it
    /// moves: an interface waits for it to settle before it says.
    /// Returns the revision its frames carry.
    pub fn set_view(&self, view: View) -> u64 {
        let mut state = self.state();
        if state.view == Some(view) {
            return state.revision;
        }
        state.view = Some(view);
        state.retire_renders();
        self.submit(&mut state)
    }

    /// Changes photo `key`'s recipe with `change`, one History step once
    /// `gesture` is released, and renders it. `change` works on a copy, which
    /// becomes the recipe once it returns: one that panics changes nothing.
    /// It runs with the editor locked, so it doesn't call the editor and
    /// does nothing slow (a measure of the photo is made on a
    /// [`Snapshot`]'s decode first). A change that changes nothing (a value
    /// refused, the same value again) renders nothing new, and gives the
    /// last revision.
    pub fn edit<T>(
        &self,
        key: PhotoKey,
        gesture: Gesture,
        change: impl FnOnce(&Photo, &mut Recipe) -> T,
    ) -> Result<Edited<T>> {
        let mut state = self.state();
        let document = state.document(key)?;
        let mut recipe = document.session.recipe().clone();
        let value = change(&document.photo, &mut recipe);
        let changed = recipe != *document.session.recipe();
        document.session.edit(gesture, |shown| *shown = recipe);
        let revision = self.submit_if(&mut state, changed);
        Ok(Edited { value, revision })
    }

    /// Sets `parameter` of photo `key` back to what the photo starts from
    /// without an edit ([`Current::starting_recipe`]), as one History step.
    /// Returns the revision its frames carry, the last one when it was
    /// there already.
    pub fn reset(&self, key: PhotoKey, parameter: Parameter) -> Result<u64> {
        let start = self.state().document(key)?.start.clone();
        self.edit(key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, parameter, photo.value(&start, parameter))
        })
        .and_then(|edited| edited.value.map(|()| edited.revision))
    }

    /// Ends a gesture of photo `key` let go of without a last change, as its
    /// History step. Nothing when `key` is not the photo shown.
    pub fn release(&self, key: PhotoKey) {
        if let Ok(document) = self.state().document(key) {
            document.session.release();
        }
    }

    /// Undoes photo `key`'s latest step and renders it: the revision its
    /// frames carry, or `None` when there was no step.
    pub fn undo(&self, key: PhotoKey) -> Result<Option<u64>> {
        self.step(key, EditSession::undo)
    }

    /// Redoes photo `key`'s step undone last and renders it: the revision its
    /// frames carry, or `None` when there was none.
    pub fn redo(&self, key: PhotoKey) -> Result<Option<u64>> {
        self.step(key, EditSession::redo)
    }

    fn step(&self, key: PhotoKey, step: fn(&mut EditSession) -> bool) -> Result<Option<u64>> {
        let mut state = self.state();
        let moved = step(&mut state.document(key)?.session);
        Ok(moved.then(|| self.submit(&mut state)))
    }

    /// Reads photo `key`, under the editor's lock. Refused as
    /// [`ErrorKind::NotOpen`] once another photo has taken its place. `read`
    /// runs with the editor locked, so it takes what it needs and returns,
    /// without calling the editor.
    pub fn read<T>(&self, key: PhotoKey, read: impl FnOnce(&Current<'_>) -> T) -> Result<T> {
        let mut state = self.state();
        let document = state.document(key)?;
        Ok(read(&Current { document }))
    }

    /// Reads whichever photo is shown, under the editor's lock, as
    /// [`Editor::read`] does: `None` with no photo.
    pub fn read_shown<T>(&self, read: impl FnOnce(&Current<'_>) -> T) -> Option<T> {
        let state = self.state();
        state
            .document
            .as_ref()
            .map(|document| read(&Current { document }))
    }

    /// Photo `key` and its recipe as it is now, for work that runs later (an
    /// export, a preset). Refused as [`ErrorKind::NotOpen`] once another photo
    /// has taken its place, so a button pressed on one photo never acts on
    /// the next.
    pub fn snapshot(&self, key: PhotoKey) -> Result<Snapshot> {
        let mut state = self.state();
        let document = state.document(key)?;
        Ok(Snapshot {
            photo: document.photo.clone(),
            image: document.image.clone(),
            recipe: document.session.recipe().clone(),
        })
    }

    /// Writes photo `key`'s edit with `write` (to the app's store: a file, a
    /// database), with the recipe as it is when the write's turn comes.
    /// `write` runs with the saves locked: it doesn't save, open or close
    /// through the editor, which would wait for itself. Saves
    /// wait for one another and for a photo taking another's place, so they
    /// land in the order they were taken. It writes even with nothing
    /// unsaved, since `write` may name another place. An edit made during the
    /// write still needs saving afterwards.
    ///
    /// Refused as [`ErrorKind::NotOpen`] when `key` is not the photo shown, and
    /// `write` is not called. Otherwise the inner result is `write`'s own; a
    /// failure is kept as the session's [`save_error`](EditSession::save_error).
    pub fn save<E: std::fmt::Display>(
        &self,
        key: PhotoKey,
        write: impl FnOnce(&Recipe) -> std::result::Result<(), E>,
    ) -> Result<std::result::Result<(), E>> {
        let _ordered = lock(&self.shared.saves);
        let (save, recipe) = {
            let mut state = self.state();
            let document = state.document(key)?;
            let save = document.session.begin_save();
            let recipe = save
                .as_ref()
                .map_or_else(|| document.session.recipe().clone(), |s| s.recipe().clone());
            (save, recipe)
        };
        let written = write(&recipe);
        if let Some(save) = save {
            let mut state = self.state();
            // The photo can't have been replaced: that waits for the saves'
            // lock, held here.
            let document = state.document(key)?;
            let result = written.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"));
            document.session.finish_save(save, result);
        }
        Ok(written)
    }

    /// [`Self::submit`] when `changed`; the last revision otherwise.
    fn submit_if(&self, state: &mut State, changed: bool) -> u64 {
        if changed {
            self.submit(state)
        } else {
            state.revision
        }
    }

    /// Renders the photo shown at the view, if both are there, with the next
    /// revision, which it returns.
    fn submit(&self, state: &mut State) -> u64 {
        state.revision += 1;
        if let (Some(document), Some(view)) = (&state.document, state.view) {
            self.shared.renders.submit(RenderJob {
                tag: state.revision,
                image: document.image.clone(),
                recipe: document.session.recipe().clone(),
                view,
                cancel: state.renders.clone(),
            });
        }
        state.revision
    }
}

#[cfg(test)]
mod tests;
