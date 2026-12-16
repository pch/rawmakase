//! Extension filter instances stored in a recipe (global [`super::recipe::Recipe::filters`]
//! and per-mask [`super::masks::MaskGroup::filters`]).
//!
//! `rawmakase-model` owns the persisted edit representation independently of
//! `rawmakase-extension-protocol` so `rawmakase-core`, `rawmakase-cli`,
//! `rawmakase-engine`, and `rawmakase-wasm` remain isolated from extension crates.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum global extension filter instances on one photo.
pub const MAX_GLOBAL_FILTERS: usize = 16;
/// Maximum extension filter instances attached to one mask group.
pub const MAX_MASK_FILTERS: usize = 8;
/// Maximum serialized byte size of a single filter instance's `params` JSON map.
pub const MAX_PARAMS_JSON_BYTES: usize = 64 * 1024;

/// Pipeline stage at which a filter instance runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilterStage {
    /// After per-pixel Develop and built-in local adjustments, before sharpening,
    /// vignette, and built-in grain, in unclipped linear Rec. 2020 D65.
    Display,
    /// After built-in sharpening, vignette, and grain, before output encoding,
    /// crop, resize, and HDR roll-off, in linear Rec. 2020 D65.
    Finish,
}

impl FilterStage {
    /// Human-readable label shown on Develop filter cards.
    pub fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Finish => "Finish",
        }
    }
}

/// One persisted extension filter instance in a photo's recipe or mask group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterInstance {
    /// Unique identifier within its filter list (global or mask), stable across
    /// saves, Undo/Redo, and UI selection.
    pub instance_id: String,
    /// Owning extension's reverse-DNS identifier (e.g., `"dev.jane.portrait-optics"`).
    pub extension_id: String,
    /// Filter's local kebab-case identifier within the extension (e.g., `"film-grain"`).
    pub filter_id: String,
    /// Whether this filter instance is enabled for rendering.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Stage recorded when the instance was added (`"display"` or `"finish"`).
    pub stage: FilterStage,
    /// Parameter schema version (`>= 1`) the saved `params` conform to.
    #[serde(default = "default_one")]
    pub params_version: u32,
    /// Deterministic per-instance seed generated when added and preserved across saves.
    #[serde(default)]
    pub seed: u32,
    /// Saved parameter values keyed by parameter id. Unknown keys are preserved
    /// verbatim so older/missing extensions never destroy saved edits.
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
}

fn default_true() -> bool {
    true
}

fn default_one() -> u32 {
    1
}

static NEXT_INSTANCE_COUNTER: AtomicU64 = AtomicU64::new(1);

impl FilterInstance {
    /// Generates a fresh, unique ASCII instance identifier.
    pub fn new_instance_id() -> String {
        use std::hash::{BuildHasher, Hasher};
        let n = NEXT_INSTANCE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(n);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        format!("f-{:016x}", h.finish() ^ n.rotate_left(17))
    }

    /// Generates a fresh non-zero deterministic seed for a newly added instance.
    pub fn new_seed() -> u32 {
        use std::hash::{BuildHasher, Hasher};
        let n = NEXT_INSTANCE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(n);
        let s = (h.finish() as u32) ^ (n as u32).wrapping_mul(0x9e37_79b9);
        if s == 0 { 1 } else { s }
    }

    /// Qualified `<extension_id>/<filter_id>` key.
    pub fn key(&self) -> String {
        format!("{}/{}", self.extension_id, self.filter_id)
    }

    /// Structural validation of this filter instance (independent of whether the
    /// owning extension is installed).
    pub fn validate(&self) -> Result<()> {
        ensure!(
            is_valid_instance_id(&self.instance_id),
            "Invalid filter instance id {:?}",
            self.instance_id
        );
        ensure!(
            is_valid_extension_id(&self.extension_id),
            "Invalid filter extension id {:?}",
            self.extension_id
        );
        ensure!(
            is_valid_local_id(&self.filter_id),
            "Invalid filter id {:?}",
            self.filter_id
        );
        ensure!(
            self.params_version >= 1,
            "Filter params_version must be at least 1"
        );
        for (key, value) in &self.params {
            ensure!(
                !key.is_empty() && key.len() <= 64 && !key.chars().any(char::is_control),
                "Invalid filter parameter key {key:?}"
            );
            validate_json_value(value, 0)?;
        }
        let bytes = serde_json::to_vec(&self.params)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        ensure!(
            bytes <= MAX_PARAMS_JSON_BYTES,
            "Filter params exceed {MAX_PARAMS_JSON_BYTES} bytes"
        );
        Ok(())
    }
}

/// Validates a global or per-mask list of filter instances (count, individual
/// structure, and unique `instance_id`s).
pub fn validate_list(filters: &[FilterInstance], max: usize) -> Result<()> {
    ensure!(
        filters.len() <= max,
        "Too many extension filters ({}, max {max})",
        filters.len()
    );
    let mut seen = BTreeSet::new();
    for f in filters {
        f.validate()?;
        ensure!(
            seen.insert(f.instance_id.as_str()),
            "Duplicate filter instance id {:?}",
            f.instance_id
        );
    }
    Ok(())
}

/// Clones `filters` with fresh `instance_id`s while keeping `seed`, `enabled`,
/// `stage`, `params_version`, and `params` unchanged.
pub fn clone_with_fresh_ids(filters: &[FilterInstance]) -> Vec<FilterInstance> {
    filters
        .iter()
        .map(|f| {
            let mut copy = f.clone();
            copy.instance_id = FilterInstance::new_instance_id();
            copy
        })
        .collect()
}

fn is_valid_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Reverse-DNS extension id (`dev.jane.analog`).
pub fn is_valid_extension_id(id: &str) -> bool {
    id.len() <= 128 && id.split('.').count() >= 2 && id.split('.').all(is_valid_local_id)
}

/// Kebab-case local id (`^[a-z0-9][a-z0-9-]*$`, max 64 bytes).
pub fn is_valid_local_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn validate_json_value(value: &serde_json::Value, depth: usize) -> Result<()> {
    ensure!(depth <= 8, "Filter parameter value nested too deeply");
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::String(_) => {
            Ok(())
        }
        serde_json::Value::Number(n) => {
            ensure!(
                n.as_f64().is_some_and(f64::is_finite),
                "Filter parameter number must be finite"
            );
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                validate_json_value(item, depth + 1)?;
            }
            Ok(())
        }
        serde_json::Value::Object(map) => {
            for v in map.values() {
                validate_json_value(v, depth + 1)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str) -> FilterInstance {
        FilterInstance {
            instance_id: id.into(),
            extension_id: "dev.jane.portrait-optics".into(),
            filter_id: "film-grain".into(),
            enabled: true,
            stage: FilterStage::Finish,
            params_version: 1,
            seed: 42,
            params: BTreeMap::from([("amount".into(), serde_json::json!(25.0))]),
        }
    }

    #[test]
    fn valid_instance_round_trips_and_validates() {
        let inst = sample("f-1");
        assert!(inst.validate().is_ok());
        assert_eq!(inst.key(), "dev.jane.portrait-optics/film-grain");
        let json = serde_json::to_string(&inst).unwrap();
        let back: FilterInstance = serde_json::from_str(&json).unwrap();
        assert_eq!(back, inst);
    }

    #[test]
    fn rejects_invalid_ids_duplicate_instance_ids_and_oversized_params() {
        let mut bad = sample("f-1");
        bad.extension_id = "nodot".into();
        assert!(bad.validate().is_err());

        let mut bad = sample("f-1");
        bad.filter_id = "Bad_Case".into();
        assert!(bad.validate().is_err());

        let mut bad = sample("f-1");
        bad.params_version = 0;
        assert!(bad.validate().is_err());

        let mut bad = sample("f-1");
        bad.params.insert(
            "huge".into(),
            serde_json::Value::String("x".repeat(MAX_PARAMS_JSON_BYTES + 1)),
        );
        assert!(bad.validate().is_err());

        assert!(validate_list(&[sample("dup"), sample("dup")], MAX_GLOBAL_FILTERS).is_err());
        let too_many: Vec<_> = (0..=MAX_MASK_FILTERS)
            .map(|i| sample(&format!("f-{i}")))
            .collect();
        assert!(validate_list(&too_many, MAX_MASK_FILTERS).is_err());
    }

    #[test]
    fn clone_with_fresh_ids_preserves_seed_and_params() {
        let list = vec![sample("orig-1"), sample("orig-2")];
        let cloned = clone_with_fresh_ids(&list);
        assert_eq!(cloned.len(), 2);
        assert_ne!(cloned[0].instance_id, list[0].instance_id);
        assert_ne!(cloned[1].instance_id, list[1].instance_id);
        assert_ne!(cloned[0].instance_id, cloned[1].instance_id);
        assert_eq!(cloned[0].seed, list[0].seed);
        assert_eq!(cloned[0].params, list[0].params);
    }
}
