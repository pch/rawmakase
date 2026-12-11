//! Routes macOS Touch Bar choices through the same editor operations as the UI.
use crate::app::{
    Editor, Module,
    develop::{before_after::Compare, state::Tool},
    library::photo_metadata::Edit,
};
use crate::window_platform::touchbar::{
    Action, ColorLabel, DevelopState, Flag, MetadataState, Mode, State, Toggle,
};

impl Editor {
    /// Current Touch Bar layout and control state derived from the editor.
    pub(in crate::app) fn touchbar_state(&self) -> State {
        let library = self.core.library.is_some();
        if !library || self.onboarding.visible {
            return State::default();
        }
        let free = !self.core.activity.is_busy()
            && !self.workspace_modal()
            && !self.core.close.is_confirming_work();
        let workspace = free && library && !self.onboarding.visible;
        // Over the People view, the photos the selection holds are hidden.
        let photos = workspace && !self.people_hides_photos();
        let selected = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.selected())
            .is_some();
        let mode = match self.core.module {
            Module::Library => Mode::Library,
            Module::Develop => Mode::Develop,
        };
        let metadata_enabled = match self.core.module {
            Module::Library => photos && selected,
            Module::Develop => workspace && self.core.document.catalog_photo.is_some(),
        };
        let (flag, rating, label) = self.touchbar_metadata();
        let develop_ready = workspace
            && self.core.module == Module::Develop
            && self.core.document.metadata.is_some();
        let before_active = matches!(
            self.view.compare,
            Compare::BeforeOnly | Compare::SideBySide(_) | Compare::Split(_)
        );

        State {
            mode,
            can_export: photos && selected,
            metadata: MetadataState {
                enabled: metadata_enabled,
                flag,
                rating,
                label,
            },
            develop: DevelopState {
                can_undo: free && self.can_undo(),
                can_redo: free && self.can_redo(),
                before_after: Toggle {
                    enabled: develop_ready,
                    active: before_active,
                },
                clipping: Toggle {
                    enabled: develop_ready,
                    active: self.view.clipping.both_on(),
                },
                can_auto_tone: develop_ready && !self.core.document.auto.is_running(),
                crop: Toggle {
                    enabled: develop_ready,
                    active: self.view.tool() == Tool::Crop,
                },
            },
        }
    }

    fn touchbar_metadata(&self) -> (Option<Flag>, Option<u8>, Option<ColorLabel>) {
        let Some(library) = self.core.library.as_ref() else {
            return (None, None, None);
        };
        if self.core.module == Module::Develop {
            let Some(photo) = self
                .core
                .document
                .catalog_photo
                .and_then(|id| library.photo(id))
            else {
                return (None, None, None);
            };
            return (
                Flag::from_catalog(photo.flag),
                u8::try_from(photo.rating.clamp(0, 5)).ok(),
                ColorLabel::from_catalog(&photo.label),
            );
        }
        if self.people_hides_photos() {
            return (None, None, None);
        }
        let ids = library.selected_ids();
        let mut iter = ids.iter().filter_map(|id| library.photo(*id));
        let Some(first) = iter.next() else {
            return (None, None, None);
        };
        let mut flag = Flag::from_catalog(first.flag);
        let mut rating = u8::try_from(first.rating.clamp(0, 5)).ok();
        let mut label = ColorLabel::from_catalog(&first.label);
        for photo in iter {
            if flag != Flag::from_catalog(photo.flag) {
                flag = None;
            }
            if rating != u8::try_from(photo.rating.clamp(0, 5)).ok() {
                rating = None;
            }
            if label != ColorLabel::from_catalog(&photo.label) {
                label = None;
            }
            if flag.is_none() && rating.is_none() && label.is_none() {
                break;
            }
        }
        (flag, rating, label)
    }

    fn touchbar_action_enabled(&self, action: Action) -> bool {
        let state = self.touchbar_state();
        match action {
            Action::Flag(_) | Action::Rating(_) | Action::ColorLabel(_) => {
                state.mode != Mode::Hidden && state.metadata.enabled
            }
            Action::Undo => state.mode == Mode::Develop && state.develop.can_undo,
            Action::Redo => state.mode == Mode::Develop && state.develop.can_redo,
            Action::BeforeAfter => {
                state.mode == Mode::Develop && state.develop.before_after.enabled
            }
            Action::Clipping => state.mode == Mode::Develop && state.develop.clipping.enabled,
            Action::AutoTone => state.mode == Mode::Develop && state.develop.can_auto_tone,
            Action::Crop => state.mode == Mode::Develop && state.develop.crop.enabled,
            Action::Export => state.can_export,
        }
    }

    pub(in crate::app) fn touchbar_action(&mut self, action: Action) {
        self.sync_undo();
        // Revalidate when dispatched: a queued tap may precede a modal or job.
        if !self.touchbar_action_enabled(action) {
            return;
        }
        let current = self.touchbar_state().metadata;
        match action {
            Action::Flag(flag) => {
                let next = if current.flag == Some(flag) {
                    0
                } else {
                    flag.as_catalog()
                };
                if let Err(error) = self.command_metadata(Edit::Flag(next), None, false) {
                    self.core
                        .messages
                        .fail(format!("Metadata could not be saved: {}", error.message));
                }
            }
            Action::Rating(rating) => {
                if rating > 5 {
                    return;
                }
                let next = if rating > 0 && current.rating == Some(rating) {
                    0
                } else {
                    i32::from(rating)
                };
                if let Err(error) = self.command_metadata(Edit::Rating(next), None, false) {
                    self.core
                        .messages
                        .fail(format!("Metadata could not be saved: {}", error.message));
                }
            }
            Action::ColorLabel(label) => {
                let next = if label != ColorLabel::None && current.label == Some(label) {
                    ""
                } else {
                    label.as_catalog()
                };
                if let Err(error) = self.command_metadata(Edit::Label(next.into()), None, false) {
                    self.core
                        .messages
                        .fail(format!("Metadata could not be saved: {}", error.message));
                }
            }
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::BeforeAfter => {
                self.set_compare(self.view.compare.toggled(Compare::BeforeOnly));
            }
            Action::Clipping => self.view.toggle_clipping_both(),
            Action::AutoTone => self.start_auto(crate::app::worker::AutoKind::Settings),
            Action::Crop => self.view.toggle(Tool::Crop),
            Action::Export => self.open_export_dialog(),
        }
    }

    #[cfg(target_os = "macos")]
    pub(in crate::app) fn native_touchbar_actions(&mut self) {
        if !self.native_touchbar {
            return;
        }
        let actions = crate::window_platform::touchbar::take_actions();
        for action in actions {
            self.touchbar_action(action);
        }
    }

    #[cfg(target_os = "macos")]
    pub(in crate::app) fn update_native_touchbar(&mut self) {
        if self.native_touchbar {
            self.sync_undo();
            crate::window_platform::touchbar::update(self.touchbar_state());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::editor_with_catalog;
    use crate::camera_data::Metadata;

    #[test]
    fn touchbar_hides_during_onboarding_and_switches_between_library_and_develop()
    -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW"])?;
        editor.onboarding.visible = true;
        assert_eq!(editor.touchbar_state().mode, Mode::Hidden);

        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(None);
        let state = editor.touchbar_state();
        assert_eq!(state.mode, Mode::Library);
        assert!(!state.metadata.enabled);
        assert!(!state.can_export);

        editor.core.library.as_mut().unwrap().select(Some(ids[0]));
        let state = editor.touchbar_state();
        assert_eq!(state.mode, Mode::Library);
        assert!(state.metadata.enabled);
        assert!(state.can_export);

        editor.core.module = Module::Develop;
        editor.core.document.catalog_photo = Some(ids[0]);
        editor.core.document.metadata = Some(Metadata::default());
        let state = editor.touchbar_state();
        assert_eq!(state.mode, Mode::Develop);
        assert!(state.metadata.enabled);
        assert!(state.develop.before_after.enabled);
        assert!(state.develop.clipping.enabled);
        assert!(state.develop.can_auto_tone);
        assert!(state.develop.crop.enabled);
        Ok(())
    }

    #[test]
    fn touchbar_library_actions_update_flag_rating_and_color_and_report_mixed_selection()
    -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW", "two.ARW"])?;
        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(Some(ids[0]));

        editor.touchbar_action(Action::Flag(Flag::Pick));
        editor.touchbar_action(Action::Rating(4));
        editor.touchbar_action(Action::ColorLabel(ColorLabel::Green));
        let state = editor.touchbar_state();
        assert_eq!(state.metadata.flag, Some(Flag::Pick));
        assert_eq!(state.metadata.rating, Some(4));
        assert_eq!(state.metadata.label, Some(ColorLabel::Green));

        editor.touchbar_action(Action::Flag(Flag::Reject));
        assert_eq!(editor.touchbar_state().metadata.flag, Some(Flag::Reject));

        // Pressing the active flag again clears it.
        editor.touchbar_action(Action::Flag(Flag::Reject));
        assert_eq!(editor.touchbar_state().metadata.flag, None);
        assert_eq!(
            editor
                .core
                .library
                .as_ref()
                .unwrap()
                .photo(ids[0])
                .unwrap()
                .flag,
            0
        );

        // Selecting both photos with different ratings and labels reports mixed fields as None.
        editor.core.library.as_mut().unwrap().select_all();
        let state = editor.touchbar_state();
        assert_eq!(state.metadata.flag, None);
        assert_eq!(state.metadata.rating, None);
        assert_eq!(state.metadata.label, None);
        Ok(())
    }

    #[test]
    fn touchbar_develop_actions_update_metadata_toggle_views_and_run_undo_redo()
    -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW"])?;
        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(Some(ids[0]));
        editor.core.module = Module::Develop;
        editor.core.document.catalog_photo = Some(ids[0]);
        editor.core.document.metadata = Some(Metadata::default());

        editor.touchbar_action(Action::Flag(Flag::Pick));
        editor.touchbar_action(Action::Rating(5));
        editor.touchbar_action(Action::ColorLabel(ColorLabel::Red));
        let state = editor.touchbar_state();
        assert_eq!(state.metadata.flag, Some(Flag::Pick));
        assert_eq!(state.metadata.rating, Some(5));
        assert_eq!(state.metadata.label, Some(ColorLabel::Red));
        let photo = editor.core.library.as_ref().unwrap().photo(ids[0]).unwrap();
        assert_eq!(photo.flag, 1);
        assert_eq!(photo.rating, 5);
        assert_eq!(photo.label, "Red");

        // Pressing the active flag, rating or color again clears it.
        editor.touchbar_action(Action::Flag(Flag::Pick));
        editor.touchbar_action(Action::Rating(5));
        editor.touchbar_action(Action::ColorLabel(ColorLabel::Red));
        let state = editor.touchbar_state();
        assert_eq!(state.metadata.flag, None);
        assert_eq!(state.metadata.rating, Some(0));
        assert_eq!(state.metadata.label, Some(ColorLabel::None));
        let photo = editor.core.library.as_ref().unwrap().photo(ids[0]).unwrap();
        assert_eq!(photo.flag, 0);
        assert_eq!(photo.rating, 0);
        assert_eq!(photo.label, "");

        editor.change_edit(None, |r| r.exposure = 1.0);
        editor.sync_undo();
        assert!(editor.touchbar_state().develop.can_undo);
        assert!(!editor.touchbar_state().develop.can_redo);

        editor.touchbar_action(Action::BeforeAfter);
        assert!(editor.touchbar_state().develop.before_after.active);
        editor.touchbar_action(Action::BeforeAfter);
        assert!(!editor.touchbar_state().develop.before_after.active);

        editor.touchbar_action(Action::Clipping);
        assert!(editor.touchbar_state().develop.clipping.active);
        editor.touchbar_action(Action::Clipping);
        assert!(!editor.touchbar_state().develop.clipping.active);

        editor.touchbar_action(Action::Crop);
        assert!(editor.touchbar_state().develop.crop.active);
        editor.touchbar_action(Action::Crop);
        assert!(!editor.touchbar_state().develop.crop.active);

        editor.touchbar_action(Action::Undo);
        assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);
        editor.touchbar_action(Action::Redo);
        assert_eq!(editor.core.document.edit.recipe().exposure, 1.0);
        Ok(())
    }

    #[test]
    fn touchbar_custom_label_reports_none() -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW"])?;
        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(Some(ids[0]));
        editor
            .command_metadata(Edit::Label("Client approved".into()), None, false)
            .unwrap();
        assert_eq!(editor.touchbar_state().metadata.label, None);
        Ok(())
    }

    #[test]
    fn touchbar_blocks_actions_while_modal_or_busy() -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW"])?;
        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(Some(ids[0]));

        editor.preferences.open = true;
        let state = editor.touchbar_state();
        assert!(!state.can_export);
        assert!(!state.metadata.enabled);
        editor.touchbar_action(Action::Rating(5));
        editor.touchbar_action(Action::ColorLabel(ColorLabel::Blue));
        let photo = editor.core.library.as_ref().unwrap().photo(ids[0]).unwrap();
        assert_eq!(photo.rating, 0);
        assert_eq!(photo.label, "");

        editor.preferences.open = false;
        assert!(editor.core.activity.begin_dialog());
        let state = editor.touchbar_state();
        assert!(!state.metadata.enabled);
        editor.touchbar_action(Action::Flag(Flag::Pick));
        assert_eq!(
            editor
                .core
                .library
                .as_ref()
                .unwrap()
                .photo(ids[0])
                .unwrap()
                .flag,
            0
        );
        editor.core.activity.finish_dialog();
        Ok(())
    }

    #[test]
    fn touchbar_ignores_develop_actions_in_library() -> anyhow::Result<()> {
        let (_dir, mut editor, ids) = editor_with_catalog(&["one.ARW"])?;
        editor.onboarding.visible = false;
        editor.core.library.as_mut().unwrap().select(Some(ids[0]));

        editor.touchbar_action(Action::Crop);
        assert_ne!(editor.view.tool(), Tool::Crop);
        Ok(())
    }
}
