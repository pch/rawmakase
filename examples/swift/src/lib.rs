//! The Rust side of the Swift example: a single-view photo editor on
//! RAWmakase's library, `rawmakase-core`, which is the only RAWmakase crate it
//! depends on, shown to Swift through UniFFI.
//!
//! [`editor`] is the whole of it: one photo, its edit session and the render
//! thread, which runs the library's render loop, with the types UniFFI writes
//! the Swift side from. `scripts/build.sh` builds it as a static library for each
//! Apple target and generates the Swift.
// No `unsafe` is written here. The root can only deny it, because what UniFFI's
// scaffolding and `#[uniffi::export]` expand to allows it for itself, and
// `forbid` rejects an `allow` under it.
#![deny(unsafe_code)]

uniffi::setup_scaffolding!();

pub mod editor;
