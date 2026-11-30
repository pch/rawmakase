//! The Rust side of the Swift example: a single-view photo editor on
//! RAWmakase's library, `rawmakase-core`, which is the only RAWmakase crate it
//! depends on, shown to Swift through UniFFI.
//!
//! [`editor`] is the whole of it: the binding of the library's `Editor`,
//! which holds the photo, its edit session and its renders, with the types
//! UniFFI writes the Swift side from and the render thread.
//! `scripts/build.sh` builds it as a static library for each Apple target and
//! generates the Swift.
// No `unsafe` is written here. The root can only deny it, because what UniFFI's
// scaffolding and `#[uniffi::export]` expand to allows it for itself, and
// `forbid` rejects an `allow` under it.
#![deny(unsafe_code)]

uniffi::setup_scaffolding!();

pub mod editor;
