//! Build identity and desktop release version propagated from the root
//! workspace `Cargo.toml`.

/// Desktop application release version (e.g. `"0.11.0"`), matching the root
/// `rawmakase` package rather than this internal workspace crate's `0.1.0`.
pub const VERSION: &str = env!("RAWMAKASE_VERSION");

/// Software identifier written into sidecars and merges (`"RAWmakase X.Y.Z"`).
pub const SOFTWARE: &str = concat!("RAWmakase ", env!("RAWMAKASE_VERSION"));

/// Git commit hash embedded in release builds.
pub const COMMIT: &str = env!("RAWMAKASE_COMMIT");

/// Rust target triple this build was compiled for.
pub const TARGET: &str = env!("RAWMAKASE_TARGET");
