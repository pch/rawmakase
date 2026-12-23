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
//! never applied or credited. The profile applied is the file's Color
//! (`camera_profiles::community::preferred`), or the file itself when it has a tone
//! curve of its own. An installed profile's Apply is clicked during
//! Develop's edit frame and changes the profile in place, as the menu does, so the
//! frame records its one step. While the photo keeps what was applied, the card asks
//! whether the camera's other photos should start from it too ([`CameraDefault`]):
//! only that click changes the raw defaults. Measuring keeps each installed profile's verified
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
pub struct Downloads {
    pub task: Task,
    pub job: Option<Job>,
    pub progress: Arc<AtomicUsize>,
    /// 0 downloading, 1 publishing, 2 cancelled. Claiming publication and
    /// cancellation are exclusive, so Cancel can never report a published file
    /// as cancelled. Once publication starts the UI waits for its result.
    pub publication: Arc<AtomicU8>,
    /// The last download's failure, by catalogue profile id, for its Retry.
    pub failure: Option<(&'static str, String)>,
    /// Cameras whose offer the user dismissed, kept with the session: dismissing
    /// one camera's offer leaves every other camera's.
    pub dismissed: BTreeSet<String>,
    /// Cameras whose offer was asked for from the Profile menu this session: shown
    /// even where it would stay quiet, dismissed or not.
    pub requested: HashSet<String>,
    /// The profile the offer last applied and the load it applied it to, until the
    /// camera default it could become is set or declined.
    pub applied: Option<(u64, Arc<CameraProfile>)>,
    /// The open photo's catalogue profiles and where they are installed, measured
    /// when its camera or the profile library changes rather than every frame.
    pub measured: Option<Measured>,
}

pub struct Measured {
    pub key: (String, String),
    pub profiles: Vec<Listed>,
}

/// A catalogue profile for the open photo, as measured.
pub struct Listed {
    pub entry: &'static Entry,
    pub status: Status,
    /// The installed file's profile, read and verified as it was measured: what
    /// tells whether the photo uses this one, not its name, which another source's
    /// profile for the camera may share.
    pub installed: Option<Arc<CameraProfile>>,
    /// The Standard and Color built over the installed file
    /// (`camera_profiles::community`), which the photo may use instead.
    pub variations: Vec<CameraProfile>,
}

impl Listed {
    /// Whether `used` is the installed file or one built over it.
    pub fn uses(&self, used: &CameraProfile) -> bool {
        self.installed.as_deref().is_some_and(|p| p == used)
            || self.variations.iter().any(|p| p == used)
    }
}

impl Listed {
    pub fn measure(entry: &'static Entry, status: Status, m: &Metadata) -> Self {
        let installed = match &status {
            Status::Installed(path) => entry.read_installed(path, m).ok().map(Arc::new),
            _ => None,
        };
        let variations = installed
            .as_deref()
            .map(|p| crate::camera_profiles::community::variations(p, entry))
            .unwrap_or_default();
        Self {
            entry,
            status,
            installed,
            variations,
        }
    }
}

/// A running download and the photo it was asked for.
pub struct Job {
    pub entry: &'static Entry,
    pub origin: Origin,
}

/// The open photo when its offer was taken: the load, its file, the profile it
/// had, and the camera-look fits asked for so far. Any change means the user moved
/// on. `file` is the photo's file as opened, checked still there then: `None`, if
/// it couldn't be, and the download only installs.
pub struct Origin {
    pub load: u64,
    pub file: Option<Identity>,
    pub profile: Option<Arc<CameraProfile>>,
    pub fits: u64,
}

/// What the offer under the Profile menu shows this frame.
pub struct Offer {
    pub profiles: Vec<Offered>,
    /// The running download: its profile, the fraction done, and whether it can
    /// still be cancelled.
    pub running: Option<(&'static str, f32, bool)>,
}

pub struct Offered {
    pub entry: &'static Entry,
    pub status: Status,
    pub in_use: bool,
    pub failure: Option<String>,
}

/// The question the card asks once it has applied a profile: whether photos from this
/// camera that have no edit should start from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDefault {
    /// The applied profile's name.
    pub profile: String,
    /// The camera, as Raw Defaults names it.
    pub camera: String,
}

/// What the user asked of the offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferAction {
    Download(&'static str),
    Apply(&'static str),
    Cancel,
    Dismiss,
    /// Make the applied profile the camera's raw default.
    UseForCamera,
    /// Leave the raw defaults as they are.
    NotNow,
}

/// What the measured profiles depend on: the names the photo's camera matches by,
/// and the profile library.
pub fn measure_key(m: &Metadata, library: &str) -> (String, String) {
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
pub fn camera_key(m: &Metadata) -> String {
    format!("{} {}", m.make.trim(), m.model.trim()).to_lowercase()
}

impl Downloads {
    pub fn cancel(&mut self) {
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
    pub fn downloading(&self) -> Option<&'static str> {
        let job = self.job.as_ref().filter(|_| self.task.is_running())?;
        Some(job.entry.profile.name.as_str())
    }

    pub fn cancellable(&self) -> bool {
        self.task.is_running() && self.publication.load(Ordering::SeqCst) == 0
    }

    /// The offer state the session keeps: the cameras whose offer was dismissed.
    pub fn with_dismissed(dismissed: BTreeSet<String>) -> Self {
        Self {
            dismissed,
            ..Default::default()
        }
    }

    pub fn dismissed(&self) -> &BTreeSet<String> {
        &self.dismissed
    }

    /// Shows the open camera's offer again, even where it would stay quiet.
    pub fn request(&mut self, m: &Metadata) {
        // An explicit search also rechecks files changed outside the app.
        self.measured = None;
        self.applied = None;
        self.requested.insert(camera_key(m));
    }

    /// Puts the card away for `m`'s camera, with any question it was asking.
    pub fn dismiss(&mut self, m: &Metadata) {
        let camera = camera_key(m);
        self.requested.remove(&camera);
        self.applied = None;
        self.dismissed.insert(camera);
    }

    /// The catalogue's profiles for photo `m`, with where each is installed.
    /// Measured once per camera and profile library (`library`, its fingerprint).
    pub fn measure(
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
