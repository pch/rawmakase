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
use crate::catalog_session::PeopleEdit;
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
}

impl Library {
    /// Whether finding people is on for this catalog.
    pub(in crate::app) fn finds_people(&mut self) -> bool {
        if self.people.on.is_none() {
            self.people.on = Some(self.session.catalog().finds_people().unwrap_or(false));
        }
        self.people.on == Some(true)
    }

    /// Turns finding people on or off for this catalog. Off, the scan stops and what
    /// was found stays.
    pub(in crate::app) fn set_finds_people(&mut self, on: bool) -> anyhow::Result<()> {
        self.session.set_finds_people(on)?;
        self.people.on = Some(on);
        self.people.stopped = false;
        self.people.failure = None;
        if !on && let Some(scan) = self.people.scan.take() {
            scan.cancel();
        }
        Ok(())
    }

    /// Reads what the scan and grouping have to say, and starts them when there is
    /// work: once per frame, in every module. `models` is the face models' folder once
    /// installed; `pause` holds off a new scan while heavier work reads files.
    pub(in crate::app) fn poll_people(&mut self, models: Option<&Path>, pause: bool) {
        if !self.finds_people() {
            if let Some(scan) = self.people.scan.take() {
                scan.cancel();
            }
            return;
        }
        self.people.models = models.is_some();
        self.poll_scan();
        self.poll_grouping();
        if self.people.worker.is_none() {
            self.people.worker = Some(worker::Worker::start(self.wake()));
            self.regroup();
        }
        let idle = self.people.scan.is_none() && !self.people.stopped && !pause;
        if let (true, Some(models)) = (idle && !self.reads_suspended, models) {
            let todo = self.people_todo();
            if !todo.is_empty() {
                self.people.tried.extend(todo.iter().map(|(id, _)| *id));
                self.people.scan = Some(scan::Scan::start(todo, models.to_path_buf(), self.wake()));
            }
        }
    }

    /// The masters still to scan: online, not tried this session, and never scanned
    /// or scanned as another version of their file than the one checksummed since.
    fn people_todo(&self) -> Vec<(PhotoId, PathBuf)> {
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
        let (reads, done) = scan.poll();
        if done {
            self.people.scan = None;
        }
        for read in reads {
            match read {
                scan::Read::Scanned(scans) if !scans.is_empty() => {
                    match self.session.save_face_scans(&scans) {
                        Ok(saved) => {
                            let added = self
                                .session
                                .catalog()
                                .faces_with_ids(&saved.added)
                                .unwrap_or_default();
                            if let Some(worker) = &mut self.people.worker {
                                worker.ask(worker::Ask::Scanned {
                                    added: added.iter().map(entry).collect(),
                                    removed: saved.removed.iter().map(|f| f.0).collect(),
                                });
                            }
                            self.people.data = None;
                        }
                        Err(e) => {
                            // Scanned again after the next online check.
                            for scan in &scans {
                                self.people.tried.remove(&scan.photo);
                            }
                            self.messages
                                .warn(format!("Faces found could not be saved: {e:#}"));
                        }
                    }
                }
                scan::Read::Scanned(_) => {}
                // Tried again once more photos are online.
                scan::Read::Skipped(_) => {}
                scan::Read::Failed(e) => {
                    self.people.stopped = true;
                    self.messages.fail(format!(
                        "Finding people stopped: the models could not be loaded: {e}"
                    ));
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
        let Some(grouping) = worker.poll() else {
            return;
        };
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
            .save_face_grouping(&FACES.key(), &groups, &suggestions)
        {
            self.messages
                .warn(format!("People could not be grouped: {e:#}"));
        }
        self.people.data = None;
    }

    /// Hands grouping every face the catalog has again, after a person changed some.
    fn regroup(&mut self) {
        let catalog = self.session.catalog();
        let Ok(faces) = catalog.faces(&FACES.key()) else {
            return;
        };
        let rejections = catalog.face_rejections().unwrap_or_default();
        let highest = catalog.highest_face_group().unwrap_or(0);
        let groups = faces
            .iter()
            .filter_map(|f| Some((f.id.0, f.cluster?)))
            .collect();
        if let Some(worker) = &mut self.people.worker {
            worker.ask(worker::Ask::Reset {
                faces: faces.iter().map(entry).collect(),
                rejections: rejections.iter().map(|(f, p)| (f.0, p.0)).collect(),
                groups,
                highest,
            });
        }
    }

    /// The scan's progress, while it runs: photos done and photos to scan.
    pub(in crate::app) fn people_progress(&self) -> Option<(usize, usize)> {
        self.people.scan.as_ref().map(|s| (s.done, s.total))
    }

    /// Whether faces are being found or grouped.
    pub(in crate::app) fn finding_people(&self) -> bool {
        self.people.scan.is_some() || self.people.worker.as_ref().is_some_and(|w| w.busy())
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
    /// Not undone. The scan starts again only once finding people is turned on again.
    pub(in crate::app) fn delete_face_data(&mut self) -> anyhow::Result<()> {
        if let Some(scan) = self.people.scan.take() {
            scan.cancel();
        }
        self.session.delete_face_data()?;
        self.set_finds_people(false)?;
        self.people.tried.clear();
        self.people.data = None;
        self.people.view = Default::default();
        self.regroup();
        Ok(())
    }

    /// Makes `edit` and hands it to the undo log as `summary`.
    pub(super) fn change_people(&mut self, edit: PeopleEdit, summary: &str) {
        match self.session.change_people(edit) {
            Ok(change) => {
                self.after_people_change();
                if change.before != change.after {
                    self.messages.note(summary.to_string());
                    self.people.done.push(PeopleCommand {
                        sequence: crate::edit_session::sequence(),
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
        self.session.restore_people(rows, other)?;
        self.after_people_change();
        Ok(())
    }

    fn after_people_change(&mut self) {
        self.people.data = None;
        self.filter();
        self.fields.reload();
        self.regroup();
    }

    /// The changes to people made since the last call, for the undo log.
    pub(in crate::app) fn take_people_done(&mut self) -> Vec<PeopleCommand> {
        std::mem::take(&mut self.people.done)
    }

    /// The faces and people, read again when they changed.
    pub(super) fn people_data(&mut self) -> &Data {
        if self.people.data.is_none() {
            let catalog = self.session.catalog();
            let faces = catalog.faces(&FACES.key()).unwrap_or_default();
            let people = catalog.people().unwrap_or_default();
            let mut by_photo: HashMap<PhotoId, Vec<usize>> = HashMap::new();
            for (i, f) in faces.iter().enumerate() {
                by_photo.entry(f.photo).or_default().push(i);
            }
            self.people.data = Some(Data {
                faces,
                people,
                by_photo,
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
