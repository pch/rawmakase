//! The contract between RAWmakase and the clients that control it: the
//! `rawmakase control` command, `rawmakase-ctl` and the MCP server.
//!
//! The app listens on a loopback socket and announces it in [`Endpoint`], a
//! `control.json` file in its data folder ([`paths::data_dir`]). Clients read
//! that file, connect, and send one JSON request per line carrying
//! [`PROTOCOL`] and the endpoint's token, beside one [`Request`].
//!
//! This crate depends on nothing of the app's, so a client builds without its
//! GUI, GPU or native decoding libraries.
#![forbid(unsafe_code)]
// Every public item says what it is for: this crate is a contract other crates
// and clients build on.
#![warn(missing_docs)]
pub mod paths;
pub mod request;

pub use request::Request;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The version of the request and reply format. Both sides refuse any other.
pub const PROTOCOL: u32 = 1;

/// The name of the file announcing the socket, in the app's data folder.
pub const ENDPOINT_FILE: &str = "control.json";

/// Which document state a command applies to. Each field a client sets must
/// match the app's state, or the command is refused as stale: read the state
/// first and send its `photo_id`, `generation` and `revision` back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// The catalog photo the command is meant for.
    pub photo_id: Option<i64>,
    /// The document generation: it changes whenever another photo is opened.
    pub generation: Option<u64>,
    /// The edit's revision: it changes with every edit.
    pub revision: Option<u64>,
    /// A mask index from the state. Requires `generation` and `revision`, since
    /// masks have no lasting ids and can be removed or reordered meanwhile.
    pub mask: Option<usize>,
}

/// The tone curve a `curve` command sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurveChannel {
    /// The composite curve, of the three channels together.
    Rgb,
    /// The red channel's own curve.
    Red,
    /// The green channel's own curve.
    Green,
    /// The blue channel's own curve.
    Blue,
}

/// What a `curve` command's points must satisfy.
pub mod curve {
    /// The fewest and most points a curve has.
    pub const POINT_COUNT: [usize; 2] = [2, 32];
    /// How far apart consecutive inputs must be, strictly increasing.
    pub const MINIMUM_INPUT_SPACING: f32 = 0.00049;
    /// The highest input and output a point can have. White is 1; what lies above it, up
    /// to four stops, shows in HDR edits.
    pub const MAXIMUM: f32 = 500. / 255.;
}

/// What a `crop` command's rectangle and aspect ratio must satisfy.
pub mod crop {
    /// Smallest normalized width and height of a crop rectangle.
    pub const MINIMUM_SIZE: f32 = 0.01;

    /// Parses a literal width-over-height aspect ratio from `"W:H"` (for
    /// example `"148:100"` or `"16:9"`) or a positive decimal number
    /// (`"1.48"`).
    pub fn parse_aspect(text: &str) -> Result<f64, String> {
        let trimmed = text.trim();
        let positive = |part: &str| -> Option<f64> {
            let value: f64 = part.trim().parse().ok()?;
            (value.is_finite() && value > 0.).then_some(value)
        };
        let ratio = if let Some((w, h)) = trimmed.split_once(':') {
            if h.contains(':') {
                return Err("aspect must be a positive number or W:H ratio".into());
            }
            let (Some(w), Some(h)) = (positive(w), positive(h)) else {
                return Err("aspect must be a positive number or W:H ratio".into());
            };
            w / h
        } else {
            positive(trimmed)
                .ok_or_else(|| "aspect must be a positive number or W:H ratio".to_string())?
        };
        if !ratio.is_finite() || ratio <= 0. || !(ratio as f32).is_finite() || (ratio as f32) <= 0.
        {
            return Err("aspect must be a positive number or W:H ratio".into());
        }
        Ok(ratio)
    }
}

/// Where the running app listens, as `control.json` holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    /// The [`PROTOCOL`] the app speaks; a client refuses another.
    pub protocol: u32,
    /// A loopback TCP port.
    pub port: u16,
    /// Sent with every request; only someone who can read the file knows it.
    pub token: String,
    /// The app's process, so a stale file can be told from a live one. Clients
    /// need only the port and token, so they accept a file without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}
impl Endpoint {
    /// The endpoint file in `data_dir`.
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(ENDPOINT_FILE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_omits_nothing_and_refuses_unknown_fields() {
        let target = Target {
            photo_id: Some(7),
            generation: Some(3),
            revision: Some(12),
            mask: None,
        };
        let json = serde_json::to_value(target).unwrap();
        assert_eq!(serde_json::from_value::<Target>(json).unwrap(), target);
        assert!(serde_json::from_str::<Target>(r#"{"photo":7}"#).is_err());
        assert_eq!(
            serde_json::to_string(&CurveChannel::Rgb).unwrap(),
            r#""rgb""#
        );
    }

    /// The field names `control.json` has always had: older clients read them.
    #[test]
    fn the_endpoint_file_keeps_its_format() {
        let endpoint = Endpoint {
            protocol: PROTOCOL,
            port: 51234,
            token: "secret".into(),
            pid: Some(42),
        };
        let json = serde_json::to_string(&endpoint).unwrap();
        assert_eq!(
            json,
            r#"{"protocol":1,"port":51234,"token":"secret","pid":42}"#
        );
        assert_eq!(serde_json::from_str::<Endpoint>(&json).unwrap(), endpoint);
        let without_pid = r#"{"protocol":1,"port":51234,"token":"secret"}"#;
        assert_eq!(
            serde_json::from_str::<Endpoint>(without_pid).unwrap().pid,
            None
        );
    }
}
