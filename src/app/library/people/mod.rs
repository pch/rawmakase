//! Finding people in the Library ([People](../../../../docs/people.md)): with the
//! catalog's setting on and the models installed, the photos' faces are found in
//! the background ([`scan`]), grouped on a thread of their own ([`worker`]), and shown
//! in the People view ([`view`]) and over the Loupe ([`boxes`]). Naming, confirming,
//! rejecting, merging and removing people are each one step for Undo
//! ([`PeopleCommand`]).
mod boxes;
mod crops;
pub(super) mod scan;
mod view;
mod worker;

use super::{Library, Place};
use crate::catalog::{FaceId, FaceState, PeopleChange, Person, PersonId, PhotoId, StoredFace};
use crate::catalog_session::{Committed, PeopleEdit};
use rawmakase_faces::FACES;
use rawmakase_faces::grouping::FaceEntry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A change to faces and people, for the undo log.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PeopleCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub change: PeopleChange,
    pub place: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}
impl PeopleCommand {
    /// Takes photo `id` out of the command; the faces and people stay.
    pub(in crate::app) fn forget_photo(&mut self, id: PhotoId) {
        self.change.before.forget_photo(id);
        self.change.after.forget_photo(id);
        self.place.forget_photo(id);
    }
}

/// The catalog's faces and people as the view shows them, read again after a change.
#[derive(Default)]
pub(super) struct Data {
    pub(super) faces: Vec<StoredFace>,
    pub(super) people: Vec<Person>,
    /// Each master's faces, by index into `faces`.
    pub(super) by_photo: HashMap<PhotoId, Vec<usize>>,
    /// The size of the image each master's faces were found in.
    pub(super) sizes: HashMap<PhotoId, (u32, u32)>,
    /// The names face regions other applications named suggest for faces, until the
    /// user decides.
    pub(super) named_elsewhere: HashMap<FaceId, String>,
}

/// The face models a scan runs: their pack's folder, installed, and the ONNX Runtime
/// libraries to try, in order, which the program finds.
#[derive(Clone, Copy)]
pub(in crate::app) struct FaceModels<'a> {
    pub(in crate::app) dir: &'a Path,
    pub(in crate::app) runtime: &'a [PathBuf],
}

/// Finding people's state in the Library.
#[derive(Default)]
pub(super) struct People {
    /// The People view is shown.
    pub(super) open: bool,
    /// The catalog's setting, once read.
    on: Option<bool>,
    scan: Option<scan::Scan>,
    /// Stop was pressed: nothing is scanned again until the catalog opens again or
    /// finding people is turned on again.
    stopped: bool,
    /// Photos scanned or tried this session, so one that can't be read isn't tried on
    /// every frame; tried again once more photos are online.
    tried: HashSet<PhotoId>,
    worker: Option<worker::Worker>,
    /// How many faces and people grouping holds: counted when it last read every face,
    /// and moved by each change it was sent since, so faces removed without it being
    /// told still differ from the catalog's. A read of the catalog that finds both as
    /// they are here needs no reading of every face again. `None` when unknown.
    held: Option<(usize, usize)>,
    crops: Option<crops::Crops>,
    /// Why the models could not be loaded.
    failure: Option<String>,
    data: Option<Data>,
    /// Changes not yet handed to the shared undo log.
    done: Vec<PeopleCommand>,
    pub(super) view: view::State,
    /// A face being named over the Loupe.
    boxes: boxes::Naming,
    /// Whether the face models are installed, as last told.
    models: bool,
    /// Face boxes show over the Loupe all the time, not only under the pointer.
    pub(super) show_boxes: bool,
    /// The photos to scan as last worked out, and what they were worked out for (the
    /// session's structural generation and its number of photos); `None` once
    /// something changed that may change them.
    todo: Option<Vec<(PhotoId, PathBuf)>>,
    todo_for: (u64, usize),
    /// How many times the grouping thread was started again after it was lost.
    restarts: usize,
    /// How many times in a row grouping couldn't read the faces.
    reloads: usize,
    /// When grouping reads the faces again after it gave up, and how many times it
    /// waited so.
    read_again_at: Option<std::time::Instant>,
    rounds: usize,
    /// Saving what a scan found failed, and was said; said again only after a save
    /// succeeded.
    save_failing: bool,
    /// Reading faces back for grouping fails, for the tests.
    #[cfg(test)]
    fail_face_reads: bool,
    /// How many times the photos to scan were worked out, for the tests.
    #[cfg(test)]
    todo_reads: usize,
}

/// How many times grouping is started again after its thread is lost.
const RESTARTS: usize = 3;
/// How many times grouping reads the faces again after it couldn't, at once.
const RELOADS: usize = 3;
/// After those, how long grouping waits before reading again, twice as long each
/// time, and how many times it does.
const READ_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);
const ROUNDS: usize = 5;

impl Library {
    /// Whether finding people is on for this catalog.
    pub(in crate::app) fn finds_people(&mut self) -> bool {
        if self.people.on.is_none() {
            self.people.on = Some(self.session.catalog().finds_people().unwrap_or(false));
        }
        self.people.on == Some(true)
    }

    /// Turns finding people on or off for this catalog. Off, the scan stops and what
    /// was found stays; grouping stops too, as its answers aren't read while off, and
    /// a new one reads every face once finding people is on again.
    pub(in crate::app) fn set_finds_people(&mut self, on: bool) -> anyhow::Result<()> {
        self.session.set_finds_people(on)?;
        self.people.on = Some(on);
        if !on {
            if let Some(scan) = self.people.scan.take() {
                scan.cancel();
            }
            // Its thread ends after the step it is on; a load of every face stops
            // part way.
            self.people.worker = None;
        }
        if on {
            self.resume_finding_people();
        }
        Ok(())
    }

    /// Scans again what is still to scan, as after the face models were installed:
    /// photos tried before, a Stop and a failure to load the models are forgotten.
    pub(in crate::app) fn resume_finding_people(&mut self) {
        self.people.stopped = false;
        self.people.failure = None;
        self.people.tried.clear();
        self.people.todo = None;
        self.people.restarts = 0;
    }

    /// Sets the models' failure as a scan would, for the shots.
    #[cfg(test)]
    pub(in crate::app) fn fail_people_models(&mut self, why: &str) {
        self.people.stopped = true;
        self.people.failure = Some(why.to_string());
    }

    /// The people there are, before a change that may delete their keywords or put
    /// them back, for [`Library::people_names_changed`]; `None` while nothing groups.
    pub(super) fn people_before(&self) -> Option<Vec<PersonId>> {
        self.people.worker.as_ref()?;
        self.person_ids()
    }

    /// People's names are read again: their keywords were renamed, deleted or put
    /// back, or files read again gave other names to suggest. Grouping reads every
    /// face again only when there are other people than `before`
    /// ([`Library::people_before`]): a person whose keyword is gone names no face,
    /// and one put back names their faces again; a rename changes no one.
    pub(super) fn people_names_changed(&mut self, before: Option<Vec<PersonId>>) {
        self.people.data = None;
        if self.people.worker.is_none() {
            return;
        }
        if before.is_none() || self.person_ids() != before {
            self.reload_grouping();
        }
    }

    /// The catalog was read again after photos were added, removed, moved or made
    /// masters: faces may have gone with their photos, so the view and the Loupe
    /// read them again, and grouping does when there are other numbers of faces or
    /// people than it was last told of. Photos added have no faces until scanned,
    /// and a virtual copy has none of its own.
    pub(super) fn people_photos_changed(&mut self) {
        self.people.data = None;
        if self.people.worker.is_some()
            && (self.people.held.is_none() || self.face_counts() != self.people.held)
        {
            self.reload_grouping();
        }
    }

    /// Set Copy as Master moved the faces to another master: grouping reads every
    /// face again.
    pub(super) fn people_master_changed(&mut self) {
        self.people.data = None;
        self.reload_grouping();
    }

    /// The people whose keywords are in the catalog.
    fn person_ids(&self) -> Option<Vec<PersonId>> {
        let people = self.session.catalog().people(&FACES.key()).ok()?;
        // Listed by name: a rename can reorder them without changing anyone.
        let mut ids: Vec<PersonId> = people.into_iter().map(|p| p.id).collect();
        ids.sort();
        Some(ids)
    }

    /// How many faces the models in use found, and how many people there are.
    fn face_counts(&self) -> Option<(usize, usize)> {
        let (_, faces, people) = self.session.catalog().face_counts(&FACES.key()).ok()?;
        Some((faces, people))
    }

    /// Why the models could not be loaded, until finding people is resumed.
    pub(in crate::app) fn people_failure(&self) -> Option<&str> {
        self.people.failure.as_deref()
    }

    /// Reads what the scan and grouping have to say, and starts them when there is
    /// work: once per frame, in every module. `models` are the face models once
    /// installed; `pause` holds off a new scan while heavier work reads files.
    /// `folder_change` says a folder change writes the catalog on a connection of its
    /// own: grouping's answer waits until it ends (asked again meanwhile, it keeps the
    /// newest).
    pub(in crate::app) fn poll_people(
        &mut self,
        models: Option<FaceModels<'_>>,
        pause: bool,
        folder_change: bool,
    ) {
        if !self.finds_people() {
            if let Some(scan) = self.people.scan.take() {
                scan.cancel();
            }
            return;
        }
        self.people.models = models.is_some();
        self.poll_scan();
        // Turned off meanwhile, as a save found (perhaps by another window): no scan
        // starts.
        if !self.finds_people() {
            return;
        }
        if !folder_change {
            self.poll_grouping();
        }
        if self
            .people
            .worker
            .as_ref()
            .is_some_and(worker::Worker::gone)
        {
            self.people.worker = None;
            self.people.restarts += 1;
            if self.people.restarts > RESTARTS {
                self.messages
                    .fail("People can't be grouped this session: grouping stopped unexpectedly");
            }
        }
        if self.people.worker.is_none() && self.people.restarts <= RESTARTS {
            self.people.worker = Some(worker::Worker::start(self.wake()));
            self.reload_grouping();
        }
        if self
            .people
            .read_again_at
            .is_some_and(|at| std::time::Instant::now() >= at)
        {
            self.people.read_again_at = None;
            self.people.reloads = 0;
            self.reload_grouping();
        }
        let idle = self.people.scan.is_none() && !self.people.stopped && !pause;
        if let (true, Some(models)) = (idle && !self.reads_suspended, models) {
            let todo = self.people_todo();
            if !todo.is_empty() {
                let generation = self.session.generation();
                self.people.scan = Some(scan::Scan::start(
                    todo,
                    models.dir.to_path_buf(),
                    models.runtime.to_vec(),
                    generation,
                    self.wake(),
                ));
                self.people.todo = None;
            }
        }
    }

    /// The photos to scan, worked out again only when something changed that may
    /// change them: photos added or removed, files moved, scans saved, more photos
    /// online, checksums read, finding people turned on.
    fn people_todo(&mut self) -> Vec<(PhotoId, PathBuf)> {
        let now = (self.session.generation(), self.session.photos().len());
        if self.people.todo_for != now {
            self.people.todo = None;
            self.people.todo_for = now;
        }
        if self.people.todo.is_none() {
            #[cfg(test)]
            {
                self.people.todo_reads += 1;
            }
            self.people.todo = Some(self.read_people_todo());
        }
        self.people.todo.clone().unwrap_or_default()
    }

    /// Lets the photos to scan be worked out again: something may have changed them.
    pub(super) fn people_todo_changed(&mut self) {
        self.people.todo = None;
    }

    /// The files of `photos` were checksummed: one changed since it was scanned or
    /// tried this session is scanned again.
    pub(super) fn people_files_checked(&mut self, photos: &[PhotoId]) {
        for photo in photos {
            self.people.tried.remove(photo);
        }
        self.people.todo = None;
    }

    /// Stops a scan under way, before a change that may move files or give removed
    /// photos' ids to new ones; what it didn't save is scanned again later.
    pub(in crate::app) fn stop_people_scan(&mut self) {
        if let Some(scan) = self.people.scan.take() {
            scan.cancel();
        }
        self.people.todo = None;
    }

    /// The masters still to scan: online, not tried this session, and never scanned
    /// or scanned as another version of their file than the one checksummed since.
    fn read_people_todo(&self) -> Vec<(PhotoId, PathBuf)> {
        let catalog = self.session.catalog();
        let Ok(scanned) = catalog.face_scans(&FACES.key()) else {
            return Vec::new();
        };
        let checked = catalog.checksums().unwrap_or_default();
        self.session
            .photos()
            .iter()
            .filter(|p| p.master.is_none() && !self.people.tried.contains(&p.id))
            .filter(|p| match scanned.get(&p.id) {
                None => true,
                Some(identity) => checked.get(&p.id).is_some_and(|c| c.identity != *identity),
            })
            .filter(|p| self.is_available(&p.path))
            .map(|p| (p.id, p.path.clone()))
            .collect()
    }

    /// Saves what the scan found, and hands the faces to grouping.
    fn poll_scan(&mut self) {
        let Some(scan) = &mut self.people.scan else {
            return;
        };
        // Photos moved or removed since it started: what it read may be of others.
        if scan.generation != self.session.generation() {
            self.stop_people_scan();
            return;
        }
        let (reads, done) = scan.poll();
        if done {
            self.people.scan = None;
            self.people.todo = None;
        }
        for read in reads {
            match read {
                scan::Read::Scanned(scans) if !scans.is_empty() => {
                    self.people.tried.extend(scans.iter().map(|s| s.photo));
                    match self.session.save_face_scans(&scans) {
                        // Turned off meanwhile, perhaps in another window: the scan
                        // stops, and the setting is read again.
                        Ok(saved) if saved.off => {
                            self.stop_people_scan();
                            self.people.on = None;
                            self.people.data = None;
                            self.people.boxes = Default::default();
                            // What grouping holds may be deleted: as after Delete All
                            // Face Data here, it stops, and a new one reads the faces
                            // once finding people is on again.
                            self.people.worker = None;
                            self.people.crops = None;
                            return;
                        }
                        Ok(saved) => {
                            match self.faces_for_grouping(&saved.added) {
                                Ok(added) => {
                                    // What grouping holds, by what it is sent: faces
                                    // removed untold stay a difference.
                                    self.people.held = self.people.held.and_then(|(f, p)| {
                                        Some((
                                            (f + saved.added.len())
                                                .checked_sub(saved.removed.len())?,
                                            p,
                                        ))
                                    });
                                    if let Some(worker) = &mut self.people.worker {
                                        worker.ask(worker::Ask::Changed {
                                            faces: added.iter().map(entry).collect(),
                                            gone: saved.removed.iter().map(|f| f.0).collect(),
                                            // A face found again is still not whom
                                            // the face it was found as was not.
                                            rejected: saved
                                                .rejected
                                                .iter()
                                                .map(|(f, p)| (f.0, p.0))
                                                .collect(),
                                            unrejected: Vec::new(),
                                        });
                                    }
                                }
                                // Grouping would otherwise go on without the faces
                                // added: it reads them all again.
                                Err(_) => self.reload_grouping(),
                            }
                            self.people.data = None;
                            self.people.save_failing = false;
                        }
                        Err(e) => {
                            // Left tried: scanned again after the next online check
                            // ([`Library::retry_people`]), not on the next frame.
                            if !self.people.save_failing {
                                self.messages
                                    .warn(format!("Faces found could not be saved: {e:#}"));
                            }
                            self.people.save_failing = true;
                        }
                    }
                }
                scan::Read::Scanned(_) => {}
                // Tried again once more photos are online.
                scan::Read::Skipped(photos) => self.people.tried.extend(photos),
                scan::Read::Failed(e) => {
                    self.people.stopped = true;
                    self.messages.fail(format!("Finding people stopped: {e}"));
                    self.people.failure = Some(e);
                }
            }
        }
    }

    /// Writes grouping's answer once it has answered everything asked.
    fn poll_grouping(&mut self) {
        let Some(worker) = &mut self.people.worker else {
            return;
        };
        let Some(answer) = worker.poll() else {
            return;
        };
        let worker::Answer { grouping, known } = match answer {
            Ok(answer) => {
                self.people.reloads = 0;
                self.people.rounds = 0;
                self.people.read_again_at = None;
                answer
            }
            // The faces could not be read (the catalog busy, say): read again, a few
            // times, before saying so; then again later, waiting longer each time.
            Err(e) => {
                self.people.reloads += 1;
                if self.people.reloads <= RELOADS {
                    self.reload_grouping();
                } else if self.people.reloads == RELOADS + 1 {
                    if self.people.rounds == 0 {
                        self.messages
                            .warn(format!("People could not be grouped: {e}"));
                    }
                    if self.people.rounds < ROUNDS {
                        let wait = READ_AGAIN * 2u32.pow(self.people.rounds as u32);
                        self.people.read_again_at = Some(std::time::Instant::now() + wait);
                        self.people.rounds += 1;
                    }
                }
                return;
            }
        };
        let known: std::collections::BTreeSet<FaceId> = known.into_iter().map(FaceId).collect();
        let groups: BTreeMap<FaceId, i64> = grouping
            .groups
            .iter()
            .map(|(f, g)| (FaceId(*f), *g))
            .collect();
        let suggestions: BTreeMap<FaceId, PersonId> = grouping
            .suggestions
            .iter()
            .map(|(f, s)| (FaceId(*f), PersonId(s.person)))
            .collect();
        if let Err(e) = self
            .session
            .save_face_grouping(&FACES.key(), &known, &groups, &suggestions)
        {
            self.messages
                .warn(format!("People could not be grouped: {e:#}"));
        }
        self.people.data = None;
    }

    /// Has grouping read every face the catalog has, on its own thread: at the
    /// start, and after a change other than a scan's or a person's that may take
    /// faces away or change whose they are. Nothing while grouping is stopped
    /// (finding people off): a new one reads every face when it starts.
    fn reload_grouping(&mut self) {
        let reader = self.session.catalog().face_reader();
        let model = FACES.key();
        if let Some(worker) = &mut self.people.worker {
            worker.ask(worker::Ask::Load(reader, model));
            self.people.held = self.face_counts();
        }
    }

    /// The faces with `ids` as the catalog has them now, to hand grouping.
    fn faces_for_grouping(&self, ids: &[FaceId]) -> anyhow::Result<Vec<StoredFace>> {
        #[cfg(test)]
        anyhow::ensure!(!self.people.fail_face_reads, "the faces could not be read");
        self.session.catalog().faces_with_ids(ids)
    }

    /// Hands grouping the faces and rejections a person's change touched, as they are
    /// now that it is made (or undone: `was` to `now`).
    fn regroup_changed(
        &mut self,
        was: &crate::catalog::PeopleRows,
        now: &crate::catalog::PeopleRows,
    ) {
        let ids: Vec<FaceId> = {
            let mut ids: Vec<FaceId> = was.face_ids().chain(now.face_ids()).collect();
            ids.sort();
            ids.dedup();
            ids
        };
        // Grouping holds the faces of the models in use alone: an Undo may touch the
        // faces other models found, which it never compares with these.
        let model = FACES.key();
        // Faces that can't be read back aren't gone: grouping would leave them out
        // until something else had it read every face, so it reads them all now.
        let Ok(mut faces) = self.faces_for_grouping(&ids) else {
            self.reload_grouping();
            return;
        };
        faces.retain(|f| f.model == model);
        let gone = ids
            .iter()
            .filter(|id| !faces.iter().any(|f| f.id == **id))
            .map(|f| f.0)
            .collect();
        let before: HashSet<(FaceId, PersonId)> = was.rejections().collect();
        let after: HashSet<(FaceId, PersonId)> = now.rejections().collect();
        if let Some(worker) = &mut self.people.worker {
            worker.ask(worker::Ask::Changed {
                faces: faces.iter().map(entry).collect(),
                gone,
                rejected: after.difference(&before).map(|(f, p)| (f.0, p.0)).collect(),
                unrejected: before.difference(&after).map(|(f, p)| (f.0, p.0)).collect(),
            });
            // A person's change adds or takes away no face, only people: what grouping
            // holds of faces stays as it was sent, so faces removed untold still count.
            let people = self.face_counts().map(|(_, p)| p);
            self.people.held = self.people.held.zip(people).map(|((f, _), p)| (f, p));
        }
    }

    /// The scan's progress, while it runs: photos done and photos to scan.
    pub(in crate::app) fn people_progress(&self) -> Option<(usize, usize)> {
        self.people.scan.as_ref().map(|s| (s.done, s.total))
    }

    /// Whether faces are being found or grouped.
    pub(in crate::app) fn finding_people(&self) -> bool {
        self.people.on == Some(true)
            && (self.people.scan.is_some() || self.people.worker.as_ref().is_some_and(|w| w.busy()))
    }

    /// Stop: the scan ends after the photo it is on, and nothing more is scanned
    /// until the catalog opens again or finding people is turned on again.
    pub(in crate::app) fn stop_finding_people(&mut self) {
        self.people.stopped = true;
        if let Some(scan) = &self.people.scan {
            scan.cancel();
        }
    }

    /// The scan's progress in the top bar: "Finding people · 120 of 4,800" over a bar,
    /// with Stop.
    pub(in crate::app) fn people_progress_bar(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::app::ui::design::{Tone, radius, text};
        use eframe::egui::{self, Color32, Sense, Vec2};
        let Some((done, total)) = self.people_progress() else {
            return;
        };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(Vec2::new(210., 28.), Sense::hover());
        let painter = ui.painter();
        painter.text(
            egui::pos2(rect.left(), rect.top() + 7.),
            egui::Align2::LEFT_CENTER,
            format!(
                "Finding people · {} of {}",
                thousands(done.min(total)),
                thousands(total)
            ),
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::SOFT),
        );
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 17.),
            Vec2::new(rect.width() - 26., 4.),
        );
        let fraction = done as f32 / total.max(1) as f32;
        painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
        painter.rect_filled(
            egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction.min(1.), 4.)),
            2.,
            Color32::from_rgb(110, 150, 190),
        );
        let close = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 9., rect.center().y),
            Vec2::splat(18.),
        );
        let stop = ui
            .interact(close, ui.id().with("stop-finding-people"), Sense::click())
            .on_hover_text("Stop finding people until the catalog opens again");
        let color = palette.tone(if stop.hovered() {
            Tone::STRONG
        } else {
            Tone::SECONDARY
        });
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::Close,
            close.center(),
            13.,
            color,
        );
        if stop.clicked() {
            self.stop_finding_people();
        }
        ui.add_space(crate::app::ui::design::space::XL);
    }

    /// Lets more photos be tried, once more are online.
    pub(super) fn retry_people(&mut self) {
        self.people.tried.clear();
        self.people.todo = None;
        self.people.crops.as_mut().map(crops::Crops::retry);
    }

    /// Stops the scan, grouping and face cut-outs at exit; their threads, to wait for.
    pub(in crate::app) fn close_people(&mut self) -> Vec<crate::app::task::Stopping> {
        let mut threads = Vec::new();
        if let Some(scan) = self.people.scan.take() {
            threads.push(scan.stop());
        }
        if let Some(worker) = self.people.worker.take() {
            threads.push(worker.stop());
        }
        if let Some(crops) = self.people.crops.take() {
            threads.push(crops.stop());
        }
        threads
            .into_iter()
            .map(crate::app::task::Stopping::new)
            .collect()
    }

    /// Deletes every face, scan and person this catalog keeps; people's keywords stay.
    /// Not undone. The scan starts again only once finding people is turned on again,
    /// and grouping with it: the grouping thread lets go of every face it held, and a
    /// new one reads the faces then.
    pub(in crate::app) fn delete_face_data(&mut self) -> anyhow::Result<()> {
        if let Some(scan) = self.people.scan.take() {
            scan.cancel();
        }
        // Finding people is turned off in the same transaction: nothing after it can
        // fail and leave the deletion half said.
        self.session.delete_face_data()?;
        self.people.on = Some(false);
        self.people.failure = None;
        self.people.tried.clear();
        self.people.data = None;
        self.people.view = Default::default();
        self.people.boxes = Default::default();
        // Their threads end after the step they are on.
        self.people.worker = None;
        self.people.crops = None;
        Ok(())
    }

    /// Makes `edit` and hands it to the undo log as `summary`.
    pub(super) fn change_people(&mut self, edit: PeopleEdit, summary: &str) {
        match self.session.change_people(edit) {
            Ok(Committed {
                value: change,
                listed,
            }) => {
                if let Err(e) = listed {
                    self.messages.fail(format!(
                        "{summary}, but the catalog could not be read again: {e:#}"
                    ));
                }
                self.after_people_change(&change.before, &change.after);
                if change.before != change.after {
                    self.messages.note(summary.to_string());
                    self.people.done.push(PeopleCommand {
                        sequence: crate::app::shell::undo::sequence(),
                        change,
                        place: self.place(),
                        summary: summary.to_string(),
                    });
                }
            }
            Err(e) => self.messages.fail(format!("{summary}: {e:#}")),
        }
    }

    /// Puts faces and people back as `rows` has them, for Undo and Redo.
    pub(in crate::app) fn restore_people(
        &mut self,
        rows: &crate::catalog::PeopleRows,
        other: &crate::catalog::PeopleRows,
    ) -> anyhow::Result<()> {
        let Committed {
            value: took_over,
            listed,
        } = self.session.restore_people(rows, other)?;
        if let Err(e) = listed {
            self.messages
                .fail(format!("The catalog could not be read again: {e:#}"));
        }
        self.after_people_change(other, rows);
        // Faces and rejections outside the rows became the person's put back.
        if took_over {
            self.reload_grouping();
        }
        Ok(())
    }

    fn after_people_change(
        &mut self,
        was: &crate::catalog::PeopleRows,
        now: &crate::catalog::PeopleRows,
    ) {
        self.people.data = None;
        self.filter();
        self.fields.reload();
        self.regroup_changed(was, now);
    }

    /// The changes to people made since the last call, for the undo log.
    pub(in crate::app) fn take_people_done(&mut self) -> Vec<PeopleCommand> {
        std::mem::take(&mut self.people.done)
    }

    /// The faces and people, read again when they changed.
    pub(super) fn people_data(&mut self) -> &Data {
        if self.people.data.is_none() {
            let catalog = self.session.catalog();
            let faces = catalog.faces_shown(&FACES.key()).unwrap_or_default();
            let people = catalog.people(&FACES.key()).unwrap_or_default();
            let mut by_photo: HashMap<PhotoId, Vec<usize>> = HashMap::new();
            for (i, f) in faces.iter().enumerate() {
                by_photo.entry(f.photo).or_default().push(i);
            }
            let sizes = catalog.face_scan_sizes(&FACES.key()).unwrap_or_default();
            let named_elsewhere = catalog
                .faces_named_elsewhere(&FACES.key())
                .unwrap_or_default();
            self.people.data = Some(Data {
                faces,
                people,
                by_photo,
                sizes,
                named_elsewhere,
            });
        }
        self.people.data.as_ref().expect("read above")
    }

    /// The cut-out of a face, asked for when it isn't there yet.
    pub(super) fn face_crop(
        &mut self,
        ctx: &eframe::egui::Context,
        face: &StoredFace,
    ) -> Option<eframe::egui::TextureHandle> {
        let path = self.photo(face.photo)?.path.clone();
        if self.people.crops.is_none() {
            self.people.crops = Some(crops::Crops::start(self.wake()));
        }
        self.people
            .crops
            .as_mut()?
            .get(ctx, face.id, &path, face.bbox)
            .cloned()
    }
}

/// `n` with commas between its thousands: "48,000".
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A catalog face as grouping takes it.
fn entry(face: &StoredFace) -> FaceEntry {
    FaceEntry {
        id: face.id.0,
        embedding: face.embedding.clone(),
        pixels: face.pixels,
        person: (face.state == FaceState::Confirmed)
            .then_some(face.person.map(|p| p.0))
            .flatten(),
    }
}

#[cfg(test)]
mod tests;
