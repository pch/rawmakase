//! Where a photo's edit puts the faces found in it, for the Library's own views
//! (the grid, Survey, the filmstrip and Compare), which show a stored render of
//! the edit rather than developing the photo. Faces are found in the photo's
//! embedded preview, upright and uncropped ([People](../../../../docs/people.md));
//! a render crops, straightens, turns, transforms and corrects the lens, and
//! [`EditGeometry`] maps their points through all of it, as Develop maps the open
//! photo's.
//!
//! The photo's metadata is read from its file's header (the whole file only when
//! the header alone can't be read), and its edit is resolved as the render's
//! was: its saved edit, else its Lightroom edit, else the raw defaults. That
//! happens on a thread of its own, once for each render, which its preview
//! identity names; the last few are kept, and one whose photo or edit couldn't
//! be read is worked out again after a while ([`UNREADABLE_FOR`]). Nothing is
//! written: the catalog and the preview cache stay as they were.
//!
//! A file saved again at its path keeps its renders' identities, so its
//! geometry is forgotten ([`Placing::renew`]) and worked out again, and an
//! answer for it from before is dropped.
//!
//! The thread ends at exit after the photo it is on ([`Placing::stop`]); a
//! photo whose header can't be read is opened whole, so that wait is at most
//! one file's read.
use crate::app::worker::Latest;
use crate::camera_data::Metadata;
use crate::catalog::PhotoId;
use crate::develop::ViewMapping;
use crate::edits::EditRecord;
use crate::libraries::Libraries;
use crate::model::recipe::Recipe;
use crate::raw_defaults::DevelopDefaults;
use rawmakase_cancel::Cancel;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

/// Renders whose geometry is kept: the photos the views showed last.
const KEPT: usize = 16;
/// Photos worked out at once: the grid's, and Compare's two. A newer one
/// takes the place of the oldest waiting.
const LANES: usize = 3;
/// How long a render whose photo or edit couldn't be read is answered so
/// before it is worked out again: its file may have been out of reach for a
/// while, as on a volume unplugged and plugged back in.
const UNREADABLE_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// Why faces can't be placed on a render whose edit still needs the photo's
/// pixels measured (a copied Straighten Auto, or Upright without its
/// analysis): Develop measures them once the photo is open.
pub(in crate::app) const NOT_MEASURED: &str = "Not measured: eyes show in Develop";
/// Why faces can't be placed on a render whose photo or edit can't be read.
pub(in crate::app) const UNREADABLE: &str = "Edit unreadable: eyes show in Develop";

/// A stored render of photo `photo`, at `path`, of the edit its preview
/// `identity` names ([`rawmakase_app::app::library::preview_build_worker::identity`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Wanted {
    pub(in crate::app) photo: PhotoId,
    pub(in crate::app) path: PathBuf,
    pub(in crate::app) identity: String,
}

/// What a render's geometry depends on: the photo's metadata and its edit as
/// the render resolved it.
#[derive(Debug)]
pub(in crate::app) struct EditGeometry {
    metadata: Metadata,
    recipe: Recipe,
}
impl EditGeometry {
    /// Where a point of the photo is in the render: from image space (the
    /// camera's default crop, turned upright) to fractions of the rendered
    /// view.
    pub(in crate::app) fn mapping(&self) -> ViewMapping<'_> {
        ViewMapping::for_metadata(&self.metadata, &self.recipe)
    }
}

/// Whether the faces can be placed on a render, and how.
#[derive(Clone, Debug)]
pub(in crate::app) enum Placed {
    Ready(Arc<EditGeometry>),
    /// They can't, for the reason given.
    Unplaced(&'static str),
}

/// A render's geometry to work out, with what it needs captured on the UI
/// thread, as the render's own build captures them.
pub(in crate::app) struct Job {
    pub(in crate::app) wanted: Wanted,
    pub(in crate::app) record: EditRecord,
    pub(in crate::app) defaults: Arc<DevelopDefaults>,
    pub(in crate::app) libraries: Libraries,
}

/// A job as submitted: `renewals` counts the files saved again before it, so
/// an answer read from a file's earlier version is known.
struct Stamped {
    job: Job,
    renewals: u64,
}

/// The renders' geometry, worked out on a thread of its own.
pub(in crate::app) struct Placing {
    worker: Latest<Stamped>,
    done: Receiver<(Wanted, u64, Placed)>,
    /// Answers, newest last, with when an [`UNREADABLE`] one is worked out
    /// again.
    kept: VecDeque<(Wanted, Placed, Option<std::time::Instant>)>,
    /// Submitted and not yet answered, with the count of renewals each was
    /// submitted after: a job replaced before it ran is told from a later
    /// one for the same render.
    asked: Vec<(Wanted, u64)>,
    /// Looked up by a view and neither answered nor asked, for the editor to
    /// capture and submit ([`Self::take_wants`]).
    wants: Vec<Wanted>,
    /// Wakes the UI once when a new render is recorded in [`Self::wants`], so
    /// `Editor::place_faces` submits it on the next frame even when no other
    /// input or worker wake occurs.
    wake: rawmakase_app::catalog_session::Wake,
    lane: usize,
    /// Files saved again so far.
    renewals: u64,
    /// Each file saved again, with the count of renewals after it was: an
    /// answer for it from a job submitted before is dropped.
    renewed: Vec<(PathBuf, u64)>,
    /// How long an [`UNREADABLE`] answer is kept: [`UNREADABLE_FOR`].
    unreadable_for: std::time::Duration,
}

impl Placing {
    pub(in crate::app) fn start(wake: rawmakase_app::catalog_session::Wake) -> Self {
        Self::with(wake, geometry)
    }

    fn with(
        wake: rawmakase_app::catalog_session::Wake,
        work: fn(&Job) -> anyhow::Result<Option<EditGeometry>>,
    ) -> Self {
        let (tx, done) = channel();
        let worker_wake = wake.clone();
        let worker = Latest::with_lanes(LANES, move |Stamped { job, renewals }: Stamped| {
            // A panic answers too, or the render would wait for ever.
            let placed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&job)));
            let placed = match placed {
                Ok(Ok(Some(geometry))) => Placed::Ready(Arc::new(geometry)),
                Ok(Ok(None)) => Placed::Unplaced(NOT_MEASURED),
                Ok(Err(_)) | Err(_) => Placed::Unplaced(UNREADABLE),
            };
            if tx.send((job.wanted, renewals, placed)).is_ok() {
                worker_wake();
            }
        });
        Self {
            worker,
            done,
            kept: VecDeque::new(),
            asked: Vec::new(),
            wants: Vec::new(),
            wake,
            lane: 0,
            renewals: 0,
            renewed: Vec::new(),
            unreadable_for: UNREADABLE_FOR,
        }
    }

    /// Whether render `wanted` is submitted and not yet answered.
    fn is_asked(&self, wanted: &Wanted) -> bool {
        self.asked.iter().any(|(w, _)| w == wanted)
    }

    /// The geometry of render `wanted`, once worked out; until then `None`,
    /// and it is wanted.
    pub(in crate::app) fn get(&mut self, wanted: &Wanted) -> Option<Placed> {
        self.poll();
        let now = std::time::Instant::now();
        self.kept
            .retain(|(w, _, again)| w != wanted || again.is_none_or(|at| at > now));
        if let Some((_, placed, _)) = self.kept.iter().find(|(w, ..)| w == wanted) {
            return Some(placed.clone());
        }
        if !self.is_asked(wanted) && !self.wants.contains(wanted) {
            self.wants.push(wanted.clone());
            (self.wake)();
        }
        None
    }

    /// The renders wanted since this was last called.
    pub(in crate::app) fn take_wants(&mut self) -> Vec<Wanted> {
        std::mem::take(&mut self.wants)
    }

    /// Works out `job`'s render. A job still waiting in its lane gives way, and
    /// is wanted again the next time a view looks it up.
    pub(in crate::app) fn submit(&mut self, job: Job) {
        if self.is_asked(&job.wanted) {
            return;
        }
        let renewals = self.renewals;
        self.asked.push((job.wanted.clone(), renewals));
        let lane = self.lane;
        self.lane = (self.lane + 1) % LANES;
        if let Some(replaced) = self.worker.submit_to(lane, Stamped { job, renewals }) {
            let replaced = (replaced.job.wanted, replaced.renewals);
            self.asked.retain(|asked| *asked != replaced);
        }
    }

    /// Records that render `wanted`'s edit couldn't be read before a job was
    /// submitted, so views stop waiting on it until [`UNREADABLE_FOR`] passes.
    pub(in crate::app) fn unreadable(&mut self, wanted: Wanted) {
        self.asked.retain(|(w, _)| *w != wanted);
        self.wants.retain(|w| *w != wanted);
        self.kept.retain(|(w, ..)| *w != wanted);
        let again = std::time::Instant::now() + self.unreadable_for;
        self.kept
            .push_back((wanted, Placed::Unplaced(UNREADABLE), Some(again)));
        while self.kept.len() > KEPT {
            self.kept.pop_front();
        }
    }

    /// Forgets the geometry of the renders of the file at `path`, saved again
    /// by another program: their metadata may have changed, though their
    /// identities haven't. They are worked out again when next looked up.
    pub(in crate::app) fn renew(&mut self, path: &std::path::Path) {
        self.renewals += 1;
        self.renewed.retain(|(p, _)| p != path);
        self.renewed.push((path.to_path_buf(), self.renewals));
        self.kept.retain(|(w, ..)| w.path != path);
        self.asked.retain(|(w, _)| w.path != path);
        self.wants.retain(|w| w.path != path);
    }

    /// Takes in what the thread has answered.
    fn poll(&mut self) {
        while let Ok((wanted, renewals, placed)) = self.done.try_recv() {
            let before_renewal = self
                .renewed
                .iter()
                .any(|(p, at)| *p == wanted.path && renewals < *at);
            if before_renewal {
                continue;
            }
            self.asked.retain(|(w, _)| *w != wanted);
            self.kept.retain(|(w, ..)| *w != wanted);
            let again = matches!(placed, Placed::Unplaced(UNREADABLE))
                .then(|| std::time::Instant::now() + self.unreadable_for);
            self.kept.push_back((wanted, placed, again));
            while self.kept.len() > KEPT {
                self.kept.pop_front();
            }
        }
    }

    /// Stops the thread at exit, after the photo it is on.
    pub(in crate::app) fn stop(&mut self) -> rawmakase_app::app::task::lifecycle::Stopping {
        self.worker.stop()
    }
}

/// `job`'s render's geometry: `None` when its edit still needs the photo's
/// pixels measured.
fn geometry(job: &Job) -> anyhow::Result<Option<EditGeometry>> {
    let path = &job.wanted.path;
    let lenses = &job.libraries.lenses;
    let metadata = match crate::photo::source_metadata(path, lenses) {
        Ok(metadata) => metadata,
        Err(_) => crate::photo::open_source(path, lenses, Cancel::NEVER)?
            .metadata()
            .clone(),
    };
    // A camera profile doesn't move a point, so the installed ones do, as
    // they resolve an edit; no look is fitted for a photo without color data.
    let (profiles, _) = job.libraries.profiles.installed(&metadata);
    let recipe =
        crate::edits::resolve(&job.record, path, &metadata, &profiles, &job.defaults)?.recipe;
    Ok(EditGeometry::rendered(metadata, &recipe))
}

impl EditGeometry {
    /// The geometry of `recipe` as it renders, with its switched-off panels
    /// bypassed, as the render and Develop bypass them: `None` when it still
    /// needs the photo's pixels measured.
    fn rendered(metadata: Metadata, recipe: &Recipe) -> Option<Self> {
        let mut recipe = recipe.as_rendered().into_owned();
        let complete = crate::develop::upright::complete_from_metadata(&mut recipe, &metadata);
        complete.then_some(Self { metadata, recipe })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn job(photo: i64) -> Job {
        Job {
            wanted: Wanted {
                photo: PhotoId(photo),
                path: PathBuf::from(format!("{photo}.jpg")),
                identity: "edit".into(),
            },
            record: EditRecord::default(),
            defaults: Arc::new(DevelopDefaults::default()),
            libraries: Libraries::default(),
        }
    }

    fn answer(placing: &mut Placing, wanted: &Wanted) -> Placed {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(placed) = placing.get(wanted) {
                return placed;
            }
            assert!(Instant::now() < deadline, "no answer for {wanted:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A switched-off panel moves no point, as it moves none in the render:
    /// Transform's offset stays in the edit, off.
    #[test]
    fn a_switched_off_transform_moves_no_eye() {
        use crate::model::panels::{Panel, PanelState};
        let metadata = Metadata {
            width: 300,
            height: 200,
            crop_width: 300,
            crop_height: 200,
            ..Default::default()
        };
        let mut recipe = Recipe::default();
        recipe.transform.offset_x = 0.2;
        let on = EditGeometry::rendered(metadata.clone(), &recipe).expect("complete");
        let moved = on.mapping().to_view([0.6, 0.4]);
        assert!((moved[0] - 0.6).abs() > 0.01, "{moved:?}");
        recipe.panels.set(Panel::Transform, PanelState::Off);
        let off = EditGeometry::rendered(metadata, &recipe).expect("complete");
        let still = off.mapping().to_view([0.6, 0.4]);
        assert!(
            (still[0] - 0.6).abs() < 1e-4 && (still[1] - 0.4).abs() < 1e-4,
            "{still:?}"
        );
    }

    /// A file saved again drops the geometry of its renders, and an answer
    /// read from its earlier version, still being worked out, with it.
    #[test]
    fn a_file_saved_again_is_placed_again() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static GATE: Mutex<()> = Mutex::new(());
        // The file's version, and how many reads have begun.
        static VERSION: AtomicUsize = AtomicUsize::new(0);
        static READS: AtomicUsize = AtomicUsize::new(0);
        static ANSWERS: AtomicUsize = AtomicUsize::new(0);
        let gate = GATE.lock().unwrap();
        let wake = Arc::new(|| {
            ANSWERS.fetch_add(1, Ordering::SeqCst);
        });
        let mut placing = Placing::with(wake, |_| {
            let version = VERSION.load(Ordering::SeqCst);
            READS.fetch_add(1, Ordering::SeqCst);
            let _open = GATE.lock().unwrap();
            match version {
                0 => Ok(None),
                _ => anyhow::bail!("the new version"),
            }
        });
        let first = job(1);
        let wanted = first.wanted.clone();
        placing.get(&wanted);
        placing.take_wants();
        placing.submit(first);
        // The earlier version is being read when the file is saved again.
        let wait = |count: &AtomicUsize| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while count.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < deadline, "never came");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        wait(&READS);
        VERSION.store(1, Ordering::SeqCst);
        placing.renew(&wanted.path);
        ANSWERS.store(0, Ordering::SeqCst);
        drop(gate);
        // Its answer comes, and is dropped; the render is wanted again.
        wait(&ANSWERS);
        assert!(placing.get(&wanted).is_none());
        assert_eq!(placing.take_wants(), std::slice::from_ref(&wanted));
        placing.submit(job(1));
        assert!(matches!(
            answer(&mut placing, &wanted),
            Placed::Unplaced(UNREADABLE)
        ));
        placing.stop();
    }

    #[test]
    fn get_wakes_once_when_recording_a_new_want() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake = {
            let wakes = wakes.clone();
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };
        let mut placing = Placing::with(wake, |_| Ok(None));
        let wanted = job(1).wanted;
        assert!(placing.get(&wanted).is_none());
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        // Repeated polls while already wanted must not re-wake or spin.
        assert!(placing.get(&wanted).is_none());
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(placing.take_wants(), vec![wanted]);
        placing.stop();
    }

    /// A render whose file couldn't be read, as on a volume unplugged for a
    /// while, is worked out again once its answer has been kept a while; an
    /// edit that needs measuring is kept until its inputs change.
    #[test]
    fn an_unreadable_render_is_worked_out_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static READS: AtomicUsize = AtomicUsize::new(0);
        let mut placing = Placing::with(Arc::new(|| {}), |_| {
            match READS.fetch_add(1, Ordering::SeqCst) {
                0 => anyhow::bail!("out of reach"),
                _ => Ok(None),
            }
        });
        placing.unreadable_for = Duration::from_millis(300);
        let wanted = job(1).wanted;
        placing.get(&wanted);
        placing.submit(job(1));
        assert!(matches!(
            answer(&mut placing, &wanted),
            Placed::Unplaced(UNREADABLE)
        ));
        placing.take_wants();
        std::thread::sleep(Duration::from_millis(400));
        assert!(placing.get(&wanted).is_none());
        assert_eq!(placing.take_wants(), std::slice::from_ref(&wanted));
        placing.submit(job(1));
        assert!(matches!(
            answer(&mut placing, &wanted),
            Placed::Unplaced(NOT_MEASURED)
        ));
        assert!(placing.get(&wanted).is_some());
        assert!(placing.take_wants().is_empty());
        placing.stop();
    }

    /// A job from before its file was saved again, replaced while it waits,
    /// leaves the job submitted since for the same render asked: it isn't
    /// wanted, and read, twice.
    #[test]
    fn a_replaced_job_leaves_a_later_one_for_its_render_asked() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static GATE: Mutex<()> = Mutex::new(());
        static READS: AtomicUsize = AtomicUsize::new(0);
        let gate = GATE.lock().unwrap();
        let mut placing = Placing::with(Arc::new(|| {}), |_| {
            READS.fetch_add(1, Ordering::SeqCst);
            let _open = GATE.lock().unwrap();
            Ok(None)
        });
        // The thread is held on a first photo, so the rest wait in their
        // lanes.
        placing.submit(job(9));
        let deadline = Instant::now() + Duration::from_secs(10);
        while READS.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "never read");
            std::thread::sleep(Duration::from_millis(1));
        }
        let wanted = job(1).wanted;
        placing.submit(job(1));
        placing.renew(&wanted.path);
        placing.submit(job(1));
        placing.submit(job(2));
        // Into the lane of the job from before the file was saved again.
        placing.submit(job(3));
        assert!(placing.get(&wanted).is_none());
        assert!(placing.take_wants().is_empty());
        drop(gate);
        placing.stop();
    }

    /// A render is wanted once until it is answered; a failure, a panic and an
    /// edit that needs measuring each answer with why, so none waits for ever.
    #[test]
    fn every_render_asked_for_is_answered() {
        let mut placing = Placing::with(Arc::new(|| {}), |job| match job.wanted.photo.0 {
            1 => anyhow::bail!("unreadable"),
            2 => panic!("lost"),
            _ => Ok(None),
        });
        let jobs = [job(1), job(2), job(3)];
        for job in &jobs {
            assert!(placing.get(&job.wanted).is_none());
        }
        // Each is wanted once, however often it is looked up.
        assert!(placing.get(&jobs[0].wanted).is_none());
        let wants = placing.take_wants();
        assert_eq!(wants.len(), 3);
        assert!(placing.take_wants().is_empty());
        for job in jobs {
            let wanted = job.wanted.clone();
            placing.submit(job);
            // Asked, it isn't wanted again while it is worked out.
            placing.get(&wanted);
            assert!(placing.take_wants().is_empty());
        }
        let reasons: Vec<_> = wants
            .iter()
            .map(|w| match answer(&mut placing, w) {
                Placed::Unplaced(why) => why,
                Placed::Ready(_) => "ready",
            })
            .collect();
        assert_eq!(reasons, [UNREADABLE, UNREADABLE, NOT_MEASURED]);
        placing.stop();
    }

    /// A render whose edit couldn't be read before submission is recorded as
    /// unreadable at once (stopping the wait), and wanted again once
    /// `unreadable_for` has passed.
    #[test]
    fn unreadable_records_unplaced_until_retry_window() {
        let mut placing = Placing::with(Arc::new(|| {}), |_| Ok(None));
        placing.unreadable_for = Duration::from_millis(50);
        let wanted = job(1).wanted;
        assert!(placing.get(&wanted).is_none());
        assert_eq!(placing.take_wants(), std::slice::from_ref(&wanted));
        placing.unreadable(wanted.clone());
        assert!(matches!(
            placing.get(&wanted),
            Some(Placed::Unplaced(UNREADABLE))
        ));
        assert!(placing.take_wants().is_empty());
        std::thread::sleep(Duration::from_millis(70));
        assert!(placing.get(&wanted).is_none());
        assert_eq!(placing.take_wants(), std::slice::from_ref(&wanted));
        placing.stop();
    }
}
