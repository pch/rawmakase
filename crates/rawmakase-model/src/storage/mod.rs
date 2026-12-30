//! Durable application state: file identity, shared storage locations and
//! atomic writes.
pub mod bitmaps;
mod checksum;
pub mod dust_maps;
mod files;
mod formats;
mod identity;
pub mod mask_assets;
pub mod patches;
pub mod recipe_assets;

pub use checksum::{
    CHUNK as CHECKSUM_CHUNK, FileChecksum, Outcome as ChecksumRead, VERSION as CHECKSUM_VERSION,
};
#[cfg(any(test, feature = "test-support"))]
pub use files::sync_faults;
pub use files::{Replace, is_hidden, is_raw, list_raws};
pub use files::{
    atomic_json, parent_dir, persist, persist_noclobber, read_json_or_default, rename_noclobber,
    stage, staging_file, sync_dir, sync_file, write_atomic,
};
pub use formats::{RasterFormat, is_photo};
pub use identity::Stamp;
pub use identity::{FNV_OFFSET, fnv1a};
pub use identity::{IDENTITY_PREFIX, Identity};
