//! The Rust side of the Electron example: a single-view photo editor on
//! RAWmakase's library, `rawmakase-core`, which is the only RAWmakase crate it
//! depends on.
//!
//! - [`editor`] is the library's editor with what this app adds: its
//!   context, its render thread and its answers as JSON, with no Node in it.
//! - `binding` (with the `addon` feature) is the Node addon over the editor.
// No `unsafe` is written here. The editor forbids it; the root can
// only deny it, because what `#[napi]` expands to in `binding` allows it for
// itself, and `forbid` rejects an `allow` under it.
#![deny(unsafe_code)]

#[cfg(feature = "addon")]
mod binding;
pub mod editor;
