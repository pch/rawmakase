//! Window-free OS services, independent of GUI, windowing and rendering
//! policy. Window-bound adapters stay on the frontend/binary side.
pub mod clock;
pub mod credentials;
pub mod locale;
pub mod memory;
/// Menu action and key-equivalent data shared across platforms; AppKit
/// transport lives on the frontend side.
pub mod menu;
pub mod network;
pub mod open_with;
pub mod reveal;
pub mod trash;
pub mod volume;
pub mod web;
