//! Community camera profile downloads orchestration on `Editor` (state lives in
//! [`super::profile_download_state`]).
pub(in crate::app) use super::profile_download_state::{
    CameraDefault, Downloads, Offer, OfferAction, Offered,
};
use super::profile_download_state::{Job, Measured, Origin, camera_key};
#[cfg(test)]
use super::profile_download_state::{Listed, measure_key};
use crate::app::{Editor, task, worker::Event};
#[cfg(test)]
use crate::camera_data::Metadata;
#[cfg(test)]
use crate::camera_profiles::catalogue::catalogue;
use crate::camera_profiles::catalogue::{Entry, MAX_BYTES, Status};
use crate::camera_profiles::{CameraProfile, community};
use crate::develop::black_white::TreatmentChoice;
use crate::raw_defaults::{DefaultChoice, RawDefaults, camera_name};
use crate::storage::Identity;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use rawmakase_cancel::Cancel;
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::Duration,
};

impl Editor {
    /// Whether the open photo has catalogue profiles: a RAW of a camera the
    /// catalogue covers. Only then does the Profile menu offer them.
    pub(in crate::app) fn has_catalogue_profiles(&mut self) -> bool {
        let library = self.core.profile_library().to_owned();
        let installed = self.core.libraries.profiles.clone();
        match &self.core.document.metadata {
            Some(m) => !self
                .core
                .profile_download
                .measure(m, &installed, &library)
                .is_empty(),
            None => false,
        }
    }

    /// The offer for the open photo, if it shows this frame. It shows by default
    /// while the photo has the profile its defaults gave it (no profile chosen by
    /// hand), and stays quiet for a rendered file, a camera the catalogue doesn't
    /// cover, a camera whose offer the user dismissed, and where it is no use: the
    /// photo uses one of the profiles, or Adobe's profiles for the camera are
    /// imported, which take precedence. Asking for it from the Profile menu shows
    /// it anyway.
    pub(in crate::app) fn profile_offer(&mut self) -> Option<Offer> {
        let m = self.core.document.metadata.clone()?;
        let library = self.core.profile_library().to_owned();
        let installed = self.core.libraries.profiles.clone();
        let current = self.core.document.edit.recipe().profile.clone();
        let camera = camera_key(&m);
        let requested = self.core.profile_download.requested.contains(&camera);
        let dismissed = self.core.profile_download.dismissed.contains(&camera);
        let adobe = self
            .core
            .document
            .profiles
            .iter()
            .any(|p| p.name == "Adobe Standard");
        let chosen_by_hand = !self.has_default_profile();
        let failure = self.core.profile_download.failure.clone();
        let running = self.core.profile_download.job.as_ref().map(|job| {
            (
                job.entry.profile.id.as_str(),
                self.core.profile_download.progress.load(Ordering::Relaxed) as f32
                    / job.entry.profile.size as f32,
                self.core.profile_download.cancellable(),
            )
        });
        let profiles: Vec<Offered> = self
            .core
            .profile_download
            .measure(&m, &installed, &library)
            .iter()
            .map(|listed| Offered {
                entry: listed.entry,
                status: listed.status.clone(),
                in_use: current.as_deref().is_some_and(|used| listed.uses(used)),
                failure: failure
                    .as_ref()
                    .filter(|(id, _)| *id == listed.entry.profile.id)
                    .map(|(_, why)| why.clone()),
            })
            .collect();
        if profiles.is_empty() {
            return None;
        }
        let downloading = running
            .as_ref()
            .is_some_and(|(id, ..)| profiles.iter().any(|p| p.entry.profile.id == *id));
        let quiet = if requested || downloading {
            false
        } else {
            dismissed || adobe || chosen_by_hand || profiles.iter().any(|p| p.in_use)
        };
        (!quiet).then_some(Offer { profiles, running })
    }

    /// Whether to ask if the open photo's camera should start from the profile the
    /// offer just applied: while the photo still has it, where a raw default
    /// finds that very profile, and where that one click changes only this camera
    /// ([`RawDefaults::with_camera_default`]).
    pub(in crate::app) fn camera_default_offer(&self) -> Option<CameraDefault> {
        let (profile, _) = self.camera_default()?;
        Some(CameraDefault {
            profile: profile.name.clone(),
            camera: camera_name(self.core.document.metadata.as_ref()?),
        })
    }

    /// The profile the offer applied to the open photo and the raw defaults that make
    /// it the camera's, if they can.
    fn camera_default(&self) -> Option<(Arc<CameraProfile>, RawDefaults)> {
        let (load, profile) = self.core.profile_download.applied.as_ref()?;
        let m = self.core.document.metadata.as_ref()?;
        if *load != self.core.document.load_id()
            || self.core.document.edit.recipe().profile.as_ref() != Some(profile)
        {
            return None;
        }
        // An edit keeps a profile that the library has lost or that shares its name with
        // another, but a raw default finds one by name.
        let choice = DefaultChoice::profile(profile)?;
        if !choice.gives(profile, m, &self.core.document.profiles) {
            return None;
        }
        let settings = self.core.raw_defaults().settings();
        Some((profile.clone(), settings.with_camera_default(m, choice)?))
    }

    fn use_for_camera(&mut self) {
        let Some((profile, settings)) = self.camera_default() else {
            return;
        };
        let camera = self.core.document.metadata.as_ref().map(camera_name);
        self.core.profile_download.applied = None;
        match self.set_raw_defaults(settings) {
            Ok(()) => self.core.messages.done(format!(
                "Unedited {} photos now start from {}. Change it in Preferences › Raw Defaults",
                camera.unwrap_or_default(),
                profile.name
            )),
            Err(e) => self.core.messages.fail(format!(
                "The new default applies, but could not be saved for next time: {e:#}"
            )),
        }
    }

    /// Whether the open photo's profile is the one its raw defaults give it: the
    /// user hasn't chosen another.
    fn has_default_profile(&self) -> bool {
        let current = &self.core.document.edit.recipe().profile;
        let same = |default: &Option<Arc<CameraProfile>>| match (current, default) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        };
        match &self.core.document.defaults {
            Some(defaults) => same(&defaults.recipe.profile),
            None => self
                .photo_defaults()
                .is_some_and(|defaults| same(&defaults.recipe.profile)),
        }
    }

    /// Does what the offer was asked. Called during Develop's edit frame, which
    /// records an Apply as one History step, as it does a choice in the Profile menu.
    pub(in crate::app) fn profile_offer_action(
        &mut self,
        action: OfferAction,
        _ctx: &egui::Context,
    ) {
        let Some(m) = self.core.document.metadata.clone() else {
            return;
        };
        // What the offer listed for this photo.
        let listed = |measured: &Option<Measured>, id: &str| {
            measured.as_ref().and_then(|c| {
                c.profiles
                    .iter()
                    .find(|l| l.entry.profile.id == id && l.entry.fits(&m))
                    .map(|l| (l.entry, l.status.clone()))
            })
        };
        match action {
            OfferAction::Dismiss => {
                self.core.profile_download.dismiss(&m);
                let _ = self.save_session();
            }
            OfferAction::Cancel => self.core.profile_download.cancel(),
            OfferAction::UseForCamera => self.use_for_camera(),
            OfferAction::NotNow => self.core.profile_download.applied = None,
            OfferAction::Download(id) => {
                if let Some((entry, _)) = listed(&self.core.profile_download.measured, id) {
                    self.download_profile(entry, _ctx);
                }
            }
            OfferAction::Apply(id) => {
                // Installed already, as measured: its file is checked again now,
                // with no network.
                let Some((entry, status)) = listed(&self.core.profile_download.measured, id) else {
                    return;
                };
                let verified = match status {
                    Status::Installed(path) => entry.read_installed(&path, &m).ok(),
                    _ => None,
                };
                let Some(profile) = verified else {
                    self.core.profile_download.measured = None;
                    self.core
                        .messages
                        .warn(format!("{} is no longer installed", entry.profile.name));
                    return;
                };
                let profile = self.listed_profile(community::preferred(profile, entry));
                let applied = profile.clone();
                let mut draft = self.core.document.edit.recipe().clone();
                let old = draft.choose_profile(Some(profile), Some(&m));
                self.apply_profile_treatment(&mut draft, old.as_deref());
                self.change_edit(None, |r| *r = draft);
                self.applied(entry, applied);
            }
        }
    }

    pub(in crate::app) fn download_profile(&mut self, entry: &'static Entry, ctx: &egui::Context) {
        self.download_profile_using(entry, ctx, fetch);
    }

    fn download_profile_using(
        &mut self,
        entry: &'static Entry,
        _ctx: &egui::Context,
        transport: fn(&Entry, Cancel<'_>, &AtomicUsize) -> Result<Vec<u8>>,
    ) {
        if self.core.profile_download.task.is_running() {
            return;
        }
        // The import publishes into the same library; its result decides what this
        // one would be.
        if self.core.importing.is_some() {
            self.core.messages.warn(format!(
                "{} was not downloaded: wait for the import to finish",
                entry.profile.name
            ));
            return;
        }
        // Nor while Manage Profiles changes it.
        if self.managing_profiles() {
            self.core.messages.warn(format!(
                "{} was not downloaded: wait for Manage Profiles to finish",
                entry.profile.name
            ));
            return;
        }
        let Some(metadata) = self
            .core
            .document
            .metadata
            .clone()
            .filter(|m| entry.fits(m))
        else {
            return;
        };
        let Some(destination) = self
            .core
            .libraries
            .profiles
            .destination()
            .map(Path::to_path_buf)
        else {
            self.core.messages.warn(format!(
                "{} was not downloaded: there is no profile library to keep it in",
                entry.profile.name
            ));
            return;
        };
        let (id, cancel) = self.core.profile_download.task.start();
        let progress = Arc::new(AtomicUsize::new(0));
        let publication = Arc::new(AtomicU8::new(0));
        self.core.profile_download.publication = publication.clone();
        self.core.profile_download.progress = progress.clone();
        self.core.profile_download.failure = None;
        // The file as opened, if it still is: read once now, and again only if the
        // download finishes for this photo.
        let file = self.core.document.file.clone().filter(|opened| {
            self.core
                .document
                .path
                .as_deref()
                .and_then(|p| Identity::read(p).ok())
                .as_ref()
                == Some(opened)
        });
        self.core.profile_download.job = Some(Job {
            entry,
            origin: Origin {
                load: self.core.document.load_id(),
                file,
                profile: self.core.document.edit.recipe().profile.clone(),
                fits: self.core.document.camera_look.id(),
            },
        });
        task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let result = (|| {
                    let bytes = transport(entry, Cancel::new(&cancel), &progress)?;
                    entry.verify(&bytes, &metadata)?;
                    ensure!(
                        !cancel.load(Ordering::Relaxed)
                            && publication
                                .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                                .is_ok(),
                        "Profile download cancelled"
                    );
                    entry.install_into(&bytes, &metadata, &destination)
                })()
                .map_err(|e: anyhow::Error| format!("{e:#}"));
                let _ = tx.send(Event::ProfileDownloaded { id, result });
            },
            move |tx, error| {
                let _ = tx.send(Event::ProfileDownloaded {
                    id,
                    result: Err(error),
                });
            },
        );
    }

    pub(in crate::app) fn profile_downloaded(&mut self, id: u64, result: Result<PathBuf, String>) {
        // A cancellation, retry or duplicate completion cannot finish another job.
        if !self.core.profile_download.task.is_running()
            || id != self.core.profile_download.task.id()
        {
            return;
        }
        self.core.profile_download.task.finish(id);
        let Some(job) = self.core.profile_download.job.take() else {
            return;
        };
        self.core.profile_download.measured = None;
        let name = &job.entry.profile.name;
        match result {
            Err(why) => {
                self.core
                    .messages
                    .fail(format!("{name} was not installed: {why}"));
                self.core.profile_download.failure = Some((&job.entry.profile.id, why));
            }
            Ok(path) => {
                // Decided before the refresh, which may give an untouched photo
                // new defaults: that is not the user moving on.
                let apply = self.still_asked_for(&job);
                // As a manual import refreshes, without its summary or its state:
                // a lens profile import may be running meanwhile.
                self.list_profiles_after_import();
                if apply {
                    self.apply_downloaded(job.entry, &path);
                } else {
                    self.core.messages.note(format!(
                        "{name} installed: choose it in the Profile menu of a matching photo"
                    ));
                }
            }
        }
    }

    /// Whether the open photo is still the one the download was asked for, as it
    /// was: the same load of the same file, unchanged on disk (an outside program
    /// can replace or delete it with no new load), with the profile it had and no
    /// camera-look fit asked for since.
    fn still_asked_for(&self, job: &Job) -> bool {
        let origin = &job.origin;
        origin.load == self.core.document.load_id()
            && self.core.document.edit.recipe().profile == origin.profile
            && self.core.document.camera_look.id() == origin.fits
            && self
                .core
                .document
                .metadata
                .as_ref()
                .is_some_and(|m| job.entry.fits(m))
            && origin.file.as_ref().is_some_and(|file| {
                self.core.document.file.as_ref() == Some(file)
                    && self
                        .core
                        .document
                        .path
                        .as_deref()
                        .and_then(|p| Identity::read(p).ok())
                        .as_ref()
                        == Some(file)
            })
    }

    /// Uses the installed download at `path` as the open photo's, outside an edit
    /// frame, as one History step. Its file is read once and verified as the
    /// catalogue's, so a file put in its place since is never applied or credited.
    fn apply_downloaded(&mut self, entry: &Entry, path: &Path) {
        let Some(m) = self.core.document.metadata.clone() else {
            return;
        };
        let profile = match entry.read_installed(path, &m) {
            Ok(profile) => self.listed_profile(community::preferred(profile, entry)),
            Err(_) => {
                self.core.messages.warn(format!(
                    "{} was installed, but its file changed before it could be used: it was not applied",
                    entry.profile.name
                ));
                return;
            }
        };
        let applied = profile.clone();
        self.change_edit(None, |r| {
            let old = r.choose_profile(Some(profile), Some(&m));
            r.follow_profile_treatment(old.as_deref(), None);
        });
        self.applied(entry, applied);
    }

    /// The listed profile `profile` is, so the menu shows it chosen.
    fn listed_profile(&self, profile: CameraProfile) -> Arc<CameraProfile> {
        self.core
            .document
            .profiles
            .iter()
            .find(|p| ***p == profile)
            .cloned()
            .unwrap_or_else(|| Arc::new(profile))
    }

    /// Says that `profile`, `entry`'s or one built over it, was applied, and has the
    /// card ask about the camera's other photos.
    fn applied(&mut self, entry: &Entry, profile: Arc<CameraProfile>) {
        self.core.messages.done(format!(
            "{} applied, from {}",
            profile.name, entry.source.name
        ));
        self.core.profile_download.applied = Some((self.core.document.load_id(), profile));
    }
}

fn fetch(entry: &Entry, cancel: Cancel<'_>, progress: &AtomicUsize) -> Result<Vec<u8>> {
    ensure!(!cancel.is_cancelled(), "Profile download cancelled");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut response = agent
        .get(&entry.url())
        .call()
        .context("Could not download the camera profile")?;
    ensure!(
        response.status() == 200,
        "The profile's server returned {}",
        response.status()
    );
    read_body(
        response.body_mut().as_reader(),
        entry.profile.size,
        cancel,
        progress,
    )
}

/// Read at most the pinned size plus one byte, even if the host sends no length
/// or sends more than it promised. Cancellation is checked between bounded reads.
fn read_body(
    mut reader: impl Read,
    size: u64,
    cancel: Cancel<'_>,
    progress: &AtomicUsize,
) -> Result<Vec<u8>> {
    ensure!(size <= MAX_BYTES, "Profile exceeds the download limit");
    let size = size as usize;
    let mut bytes = Vec::with_capacity(size);
    let mut chunk = [0u8; 16 * 1024];
    loop {
        ensure!(!cancel.is_cancelled(), "Profile download cancelled");
        let limit = chunk.len().min(size + 1 - bytes.len());
        let n = reader
            .read(&mut chunk[..limit])
            .context("Profile download interrupted")?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        ensure!(
            bytes.len() <= size,
            "Profile download exceeds its expected size"
        );
        progress.store(bytes.len(), Ordering::Relaxed);
    }
    ensure!(!cancel.is_cancelled(), "Profile download cancelled");
    ensure!(bytes.len() == size, "Profile download is incomplete");
    Ok(bytes)
}

#[cfg(test)]
impl Editor {
    /// Starts downloading the open photo's first catalogue profile with a transport
    /// that delivers nothing and waits until cancelled: for tests of the offer.
    pub(in crate::app) fn download_waiting_for_cancel(&mut self) {
        let m = self.core.document.metadata.clone().expect("a photo");
        let entry = catalogue().matching(&m)[0];
        let ctx = self.context.clone();
        self.download_profile_using(entry, &ctx, tests::waits);
    }

    /// Measures the open photo's catalogue profiles as installed nowhere, so a test
    /// doesn't depend on this machine's profile library.
    pub(in crate::app) fn assume_catalogue_profiles_available(&mut self) {
        let m = self.core.document.metadata.clone().expect("a photo");
        let profiles = catalogue()
            .matching(&m)
            .into_iter()
            .map(|e| (e, Status::Available))
            .collect();
        self.assume_catalogue_profiles(profiles);
    }

    /// Measures the open photo's catalogue profiles as `profiles`, as found where
    /// each says: what the offer lists, without this machine's profile library.
    /// An installed one's file is read as measuring reads it.
    pub(in crate::app) fn assume_catalogue_profiles(
        &mut self,
        profiles: Vec<(&'static Entry, Status)>,
    ) {
        let m = self.core.document.metadata.clone().expect("a photo");
        self.core.profile_download.measured = Some(Measured {
            key: measure_key(&m, self.core.profile_library()),
            profiles: profiles
                .into_iter()
                .map(|(e, status)| Listed::measure(e, status, &m))
                .collect(),
        });
    }
}

#[cfg(test)]
#[path = "profile_download_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "profile_download_editor_tests.rs"]
mod editor_tests;
