//! The window around the modules: the workspace, its chrome and menus, messages, undo and quitting.
pub(in crate::app) mod automation;
pub(in crate::app) mod chrome;
#[cfg(test)]
mod chrome_editor_tests;
pub(in crate::app) mod close;
pub(in crate::app) mod commands;
pub(in crate::app) mod commands_core;
pub(in crate::app) mod crash_log;
pub(in crate::app) mod dialogs;
pub(in crate::app) mod display;
pub(in crate::app) mod exit;
pub(in crate::app) mod frame_keys;
pub(in crate::app) mod host;
pub(in crate::app) mod key_match;
pub(in crate::app) mod keymap;
pub(in crate::app) mod lights;
pub(in crate::app) mod lights_state;
pub(in crate::app) mod messages;
pub(in crate::app) mod messages_state;
#[cfg(any(target_os = "macos", test))]
pub(in crate::app) mod native_menu;
pub(in crate::app) mod panels;
pub(in crate::app) mod presentation;
pub(in crate::app) mod report_issue;
pub(in crate::app) mod shortcuts;
pub(in crate::app) mod undo;
pub(in crate::app) mod undo_core;
pub(in crate::app) mod undo_log;
pub(in crate::app) mod updates;
pub(in crate::app) mod updates_state;
pub(in crate::app) mod workspace;
