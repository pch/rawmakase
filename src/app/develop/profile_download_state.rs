//! Community camera profiles from the catalogue (`camera_profiles::catalogue`):
//! the offer under Develop's Profile menu, downloads, and applying one.
//!
//! The catalogue has three owners. The model's `camera_profiles::catalogue` owns
//! the checked-in data (`data/camera-profiles`), its validation, matching by the
//! same camera rule the profile library lists by, verification of downloaded bytes,
//! installation through the no-clobber importer and the generator; it never reaches
//! the network. This module owns the HTTP request, the task and what the offer shows
//! for the open photo: which profiles match, measured once per camera and profile
//! library rather than every frame, when it shows (by default while the photo keeps
//! its raw defaults' profile and no Adobe profile is imported), and the per-camera
//! dismissal the session keeps. `app::develop::panels::inspector::profile_offer` draws the offer under
//! Basic › Profile and only reports clicks.
//!
//! A download is a library operation, independent of the open document: it
//! captures its profile, camera metadata and destination once, and navigation does
//! not cancel it. Its completion calls `bulk_import::list_profiles_after_import`,
//! the refresh a manual camera-profile import runs, without touching a running
//! import's state or status line, so profiles, raw defaults (with the fitted default
//! kept for a photo without color data), preset support, Library previews (keeping
//! only the unchanged open photo's) and the reference refresh exactly as after a
//! manual import. Only then is the profile applied, and only to the photo it was
//! asked for, if that photo is still open (same load), its file still has the
//! [`Identity`] it was opened with (checked when the download starts and again at
//! completion: an outside replacement or deletion causes no new load), still has the
//! profile it had and no camera-look fit was asked for since: one History step
//! through `change_edit`, as a Profile menu choice is. Otherwise it is only
//! installed.
//!
//! What applies is `Entry::read_installed`: the installed file read once, bounded,
//! and verified as the download was, so a file substituted after installation is
//! never applied or credited. An installed profile's Apply is clicked during
//! Develop's edit frame and changes the profile in place, as the menu does, so the
//! frame records its one step. Measuring keeps each installed profile's verified
//! content, which says whether the photo uses it: sources may share a profile name
//! and camera. Cancellation and publication claim one atomic state, so a published
//! install cannot be reported as cancelled. Task generations reject cancelled,
//! superseded and duplicate completions; a panicking worker reports a failure
//! through the task wrapper, which clears the busy state.
use crate::app::task::lifecycle::Task;
use crate::camera_data::Metadata;
use crate::camera_profiles::CameraProfile;
use crate::camera_profiles::catalogue::{Entry, Status, catalogue};
use crate::storage::Identity;
use std::{
    collections::{BTreeSet, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
};

#[derive(Default)]
pub(in crate::app) struct Downloads {
    pub(in crate::app) task: Task,
    pub(super) job: Option<Job>,
    pub(super) progress: Arc<AtomicUsize>,
    /// 0 downloading, 1 publishing, 2 cancelled. Claiming publication and
    /// cancellation are exclusive, so Cancel can never report a published file
    /// as cancelled. Once publication starts the UI waits for its result.
    pub(super) publication: Arc<AtomicU8>,
    /// The last download's failure, by catalogue profile id, for its Retry.
    pub(super) failure: Option<(&'static str, String)>,
    /// Cameras whose offer the user dismissed, kept with the session: dismissing
    /// one camera's offer leaves every other camera's.
    pub(super) dismissed: BTreeSet<String>,
    /// Cameras whose offer was asked for from the Profile menu this session: shown
    /// even where it would stay quiet, dismissed or not.
    pub(super) requested: HashSet<String>,
    /// The open photo's catalogue profiles and where they are installed, measured
    /// when its camera or the profile library changes rather than every frame.
    pub(super) measured: Option<Measured>,
}

pub(super) struct Measured {
    pub(super) key: (String, String),
    pub(super) profiles: Vec<Listed>,
}

/// A catalogue profile for the open photo, as measured.
pub(super) struct Listed {
    pub(super) entry: &'static Entry,
    pub(super) status: Status,
    /// The installed file's profile, read and verified as it was measured: what
    /// tells whether the photo uses this one, not its name, which another source's
    /// profile for the camera may share.
    pub(super) installed: Option<Arc<CameraProfile>>,
}

impl Listed {
    pub(super) fn measure(entry: &'static Entry, status: Status, m: &Metadata) -> Self {
        let installed = match &status {
            Status::Installed(path) => entry.read_installed(path, m).ok().map(Arc::new),
            _ => None,
        };
        Self {
            entry,
            status,
            installed,
        }
    }
}

/// A running download and the photo it was asked for.
pub(super) struct Job {
    pub(super) entry: &'static Entry,
    pub(super) origin: Origin,
}

/// The open photo when its offer was taken: the load, its file, the profile it
/// had, and the camera-look fits asked for so far. Any change means the user moved
/// on. `file` is the photo's file as opened, checked still there then: `None`, if
/// it couldn't be, and the download only installs.
pub(super) struct Origin {
    pub(super) load: u64,
    pub(super) file: Option<Identity>,
    pub(super) profile: Option<Arc<CameraProfile>>,
    pub(super) fits: u64,
}

/// What the offer under the Profile menu shows this frame.
pub(in crate::app) struct Offer {
    pub(in crate::app) profiles: Vec<Offered>,
    /// The running download: its profile, the fraction done, and whether it can
    /// still be cancelled.
    pub(in crate::app) running: Option<(&'static str, f32, bool)>,
}

pub(in crate::app) struct Offered {
    pub(in crate::app) entry: &'static Entry,
    pub(in crate::app) status: Status,
    pub(in crate::app) in_use: bool,
    pub(in crate::app) failure: Option<String>,
}

/// What the user asked of the offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum OfferAction {
    Download(&'static str),
    Apply(&'static str),
    Cancel,
    Dismiss,
}

/// What the measured profiles depend on: the names the photo's camera matches by,
/// and the profile library.
pub(super) fn measure_key(m: &Metadata, library: &str) -> (String, String) {
    (
        format!(
            "{}\0{}\0{}\0{}",
            m.make,
            m.model,
            m.adobe_names.join("\0"),
            m.is_rendered()
        ),
        library.to_string(),
    )
}

/// The camera an offer is dismissed or asked for by.
pub(super) fn camera_key(m: &Metadata) -> String {
    format!("{} {}", m.make.trim(), m.model.trim()).to_lowercase()
}

impl Downloads {
    pub(in crate::app) fn cancel(&mut self) {
        if self.task.is_running()
            && self
                .publication
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            self.task.invalidate();
            self.job = None;
        }
    }

    /// The profile being downloaded, if any.
    pub(in crate::app) fn downloading(&self) -> Option<&'static str> {
        let job = self.job.as_ref().filter(|_| self.task.is_running())?;
        Some(job.entry.profile.name.as_str())
    }

    pub(super) fn cancellable(&self) -> bool {
        self.task.is_running() && self.publication.load(Ordering::SeqCst) == 0
    }

    /// The offer state the session keeps: the cameras whose offer was dismissed.
    pub(in crate::app) fn with_dismissed(dismissed: BTreeSet<String>) -> Self {
        Self {
            dismissed,
            ..Default::default()
        }
    }

    pub(in crate::app) fn dismissed(&self) -> &BTreeSet<String> {
        &self.dismissed
    }

    /// Shows the open camera's offer again, even where it would stay quiet.
    pub(in crate::app) fn request(&mut self, m: &Metadata) {
        // An explicit search also rechecks files changed outside the app.
        self.measured = None;
        self.requested.insert(camera_key(m));
    }

    pub(super) fn dismiss(&mut self, m: &Metadata) {
        let camera = camera_key(m);
        self.requested.remove(&camera);
        self.dismissed.insert(camera);
    }

    /// The catalogue's profiles for photo `m`, with where each is installed.
    /// Measured once per camera and profile library (`library`, its fingerprint).
    pub(super) fn measure(
        &mut self,
        m: &Metadata,
        installed: &crate::camera_profiles::ProfileLibrary,
        library: &str,
    ) -> &[Listed] {
        let key = measure_key(m, library);
        if self.measured.as_ref().is_none_or(|c| c.key != key) {
            let profiles = catalogue()
                .matching(m)
                .into_iter()
                .map(|e| Listed::measure(e, e.status(installed), m))
                .collect();
            self.measured = Some(Measured { key, profiles });
        }
        &self.measured.as_ref().expect("measured above").profiles
    }
}

