//! The window around the modules: the workspace, its chrome and menus, messages, undo and quitting.
pub(in crate::app) mod automation;
pub(in crate::app) use rawmakase_app::app::shell::chrome;
#[cfg(test)]
mod chrome_editor_tests;
pub(in crate::app) use rawmakase_app::app::shell::close;
pub(in crate::app) mod commands;
pub(in crate::app) use rawmakase_app::app::shell::commands_core;
pub(in crate::app) use rawmakase_app::app::shell::crash_log;
pub(in crate::app) mod dialogs;
pub(in crate::app) mod display;
pub(in crate::app) mod exit;
pub(in crate::app) mod frame_keys;
pub(in crate::app) use rawmakase_app::app::shell::host;
pub(in crate::app) use rawmakase_app::app::shell::key_match;
pub(in crate::app) use rawmakase_app::app::shell::keymap;
pub(in crate::app) mod lights;
pub(in crate::app) use rawmakase_app::app::shell::lights_state;
pub(in crate::app) mod messages;
pub(in crate::app) use rawmakase_app::app::shell::messages_state;
#[cfg(any(target_os = "macos", test))]
pub(in crate::app) mod native_menu;
pub(in crate::app) mod panels;
pub(in crate::app) mod presentation;
pub(in crate::app) mod report_issue;
pub(in crate::app) mod shortcuts;
#[cfg(any(target_os = "macos", test))]
pub(in crate::app) mod touchbar;
pub(in crate::app) mod undo;
pub(in crate::app) use rawmakase_app::app::shell::undo_log;
pub(in crate::app) mod updates;
pub(in crate::app) use rawmakase_app::app::shell::updates_state;
pub(in crate::app) mod workspace;
