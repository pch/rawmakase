//! Importing camera profiles, lens profiles and presets from the files and
//! folders the user chooses (progress state lives in [`super::bulk_import_state`]).
pub(in crate::app) use super::bulk_import_state::ImportProgress;
use crate::app::{Editor, worker::Event};
use crate::import::{Destinations, ImportKind, Summary};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

impl Editor {
    /// Starts importing `picks` in the background; the status line follows it.
    pub(in crate::app) fn import(
        &mut self,
        kind: ImportKind,
        picks: Vec<PathBuf>,
        _ctx: &egui::Context,
    ) {
        if self.core.importing.is_some() || picks.is_empty() {
            return;
        }
        // A profile download publishes into the same library: profiles, looks and
        // presets (which bring their looks) wait for it, said so rather than
        // dropped silently. Lens profiles don't touch it.
        if !matches!(kind, ImportKind::LensProfiles) && self.managing_profiles() {
            self.core.messages.warn(
                "Not imported: Manage Profiles is changing the profile library. Import again when it finishes.",
            );
            return;
        }
        if !matches!(kind, ImportKind::LensProfiles)
            && let Some(name) = self.core.profile_download.downloading()
        {
            self.core.messages.warn(format!(
                "Not imported: {name} is downloading into the profile library. Import again when it finishes."
            ));
            return;
        }
        let Some(to) = Destinations::of(
            &self.core.libraries.profiles,
            &self.core.libraries.lenses,
            &self.core.libraries.presets,
        ) else {
            self.core
                .messages
                .fail("Not imported: there is no data folder to import into.");
            return;
        };
        let progress = Arc::new(ImportProgress::new(self.core.wake.clone()));
        self.core.importing = Some(progress.clone());
        let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let first = picks[0].clone();
        let presets = self.core.libraries.presets.clone();
        crate::app::task::spawn(
            tx,
            wake,
            move |tx| {
                let summary =
                    crate::import::import(kind, &picks, &to, &presets, &|text| progress.set(text));
                let _ = tx.send(Event::Imported(Box::new(summary)));
            },
            move |tx, error| {
                let summary = Summary {
                    failed: vec![(first, error)],
                    ..Summary::new(kind)
                };
                let _ = tx.send(Event::Imported(Box::new(summary)));
            },
        );
    }
    pub(in crate::app) fn imported(&mut self, summary: Summary, ctx: &egui::Context) {
        self.core.importing = None;
        // A preset import takes the looks among its files too.
        let profiles = match summary.kind {
            ImportKind::CameraProfiles | ImportKind::Luts(_) => summary.imported,
            ImportKind::Presets => summary.profiles,
            ImportKind::LensProfiles => 0,
        };
        if profiles > 0 {
            self.list_profiles_after_import();
        }
        if matches!(summary.kind, ImportKind::LensProfiles) {
            // Drop any settled folder-mtime fast path so the immediate reopen
            // below sees newly imported profiles even under clock skew.
            self.core.libraries.lenses.invalidate();
        }
        if summary.imported > 0 {
            match summary.kind {
                ImportKind::CameraProfiles | ImportKind::Luts(_) => {}
                ImportKind::LensProfiles => {
                    // Lens profiles are matched when a photo opens: reopen it.
                    if let Some(path) = self.core.document.path.clone() {
                        let photo = self.core.document.catalog_photo;
                        self.open_raw(path, photo);
                    }
                    // And the reference photo, whose lens may now have a profile.
                    self.reload_reference();
                }
                ImportKind::Presets => self.reload_presets(ctx),
            }
        }
        let mut said = summary.message();
        if summary.has_details() {
            said.push_str(": ");
            said.push_str(&summary.details(1));
        }
        if summary.failures() > 0 && summary.done() == 0 {
            self.core.messages.fail(said);
        } else if summary.failures() > 0 || summary.done() == 0 {
            self.core.messages.warn(said);
        } else {
            self.core.messages.done(said);
        }
        self.onboarding.imported(summary);
    }
    /// Lists the open photo's profiles again once an import has added some.
    pub(in crate::app) fn list_profiles_after_import(&mut self) {
        self.core.refresh_profile_library();
        let before = self.core.document.edit.recipe().clone();
        if let Some(m) = &self.core.document.metadata {
            let listed = self.core.libraries.profiles.listed(m);
            self.core.document.profiles = crate::app::develop::camera_look::keep_fitted_default(
                &self.core.document.profiles,
                m,
                listed.profiles,
            );
            self.core.document.profile_errors = listed.errors;
            self.core.document.profile_groups = listed.groups;
            // Importing never changes an edit: the user picks a profile. A photo
            // without one follows the raw defaults, which may now resolve to an
            // imported profile.
            self.refresh_photo_defaults();
            self.refresh_preset_support();
        }
        let current = self.unchanged_current_photo(&before);
        self.refresh_library_defaults_preserving(current);
    }
}
