//! Native macOS menu transport (AppKit `NSMenu`). Plain menu action and
//! key-equivalent data live in [`crate::platform::menu`].
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{clear, install, set_key_equivalents, take_actions, update};
