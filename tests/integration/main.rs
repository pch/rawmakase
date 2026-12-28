//! Combined root integration test binary.
//!
//! Consolidating these independent CLI and API integration suites into a single
//! test crate avoids linking eight separate copies of `rawmakase` on every test
//! build. Suites documented with standalone `--test <name>` invocations
//! (`color`, `private_profiles`, `raw_fixtures`, `xmp_presets`) remain top-level
//! targets.

mod cube_import;
#[cfg(unix)]
mod no_lens_profiles;
mod opened_photos;
mod persistence;
mod render_batch;
mod render_start;
mod system_info;
mod thumbnail;
