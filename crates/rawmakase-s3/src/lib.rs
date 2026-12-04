//! Policy-free S3-compatible object storage client for RAWmakase.
//!
//! Built over `rusty-s3` (SigV4 signing) and `ureq` (TLS/HTTP) with zero GUI,
//! catalog, decoder, or renderer dependencies:
//!
//! - Separate explicit upload state machines for single `PUT`
//!   ([`SinglePutMachine`]) and multipart uploads ([`MultipartMachine`]).
//! - Distinct checksum types ([`SingleChecksum`] vs
//!   [`MultipartCompositeChecksum`]): multipart uploads use S3's composite
//!   part checksum and never compare it against a whole-object SHA-256.
//! - `CompleteMultipartUpload` XML is parsed even on HTTP 200 to detect
//!   embedded `<Error>` responses.
//! - Failed, conflicting, or cancelled multipart uploads issue
//!   `AbortMultipartUpload`.
//! - No-clobber writes use `If-None-Match: *` and are refused at configuration
//!   time when a profile declares [`Capabilities::if_none_match`] as `false`.
//! - Ambiguous lost-response writes are resolved via `HEAD` metadata/size/checksum
//!   verification before being reported as published or failed.
//! - S3 source reads send `If-Match` on the captured ETag so a source replaced
//!   mid-job fails deterministically as [`S3Error::StaleSource`].
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod checksum;
mod client;
pub mod state;
pub mod xml;

#[cfg(test)]
mod tests;

pub use checksum::{MultipartCompositeChecksum, PartChecksum, SingleChecksum};
pub use client::S3Client;
pub use state::{
    META_COMPOSITE_SHA256, META_JOB_TOKEN, META_SINGLE_SHA256, MultipartMachine, MultipartState,
    SinglePutMachine, SinglePutState,
};
pub use xml::ServiceError;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

/// Default multipart threshold and part size: 8 MiB (above S3's 5 MiB minimum).
pub const DEFAULT_MULTIPART_PART_SIZE: u64 = 8 * 1024 * 1024;
/// Minimum S3 multipart part size in production (5 MiB).
pub const MIN_PRODUCTION_PART_SIZE: u64 = 5 * 1024 * 1024;
/// Maximum allowed S3 object key length in UTF-8 bytes.
pub const MAX_KEY_BYTES: usize = 1024;

/// Static credentials for an administrator-configured S3 profile.
///
/// Secrets are redacted from [`fmt::Debug`] output.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Credentials {
    /// AWS Access Key ID (or compatible provider access key).
    pub access_key_id: String,
    /// AWS Secret Access Key.
    pub secret_access_key: String,
    /// Optional STS session token.
    #[serde(default)]
    pub session_token: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"<redacted>")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// Provider capability flags declared by an administrator profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    /// Whether the S3-compatible provider enforces `If-None-Match: *` on
    /// `PutObject` and `CompleteMultipartUpload`.
    pub if_none_match: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            if_none_match: true,
        }
    }
}

/// Administrator-defined named S3 storage profile.
///
/// Requests only reference a profile by name and an object key; endpoints,
/// buckets, regions, capability flags, and credentials stay inside the
/// administrator's configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Logical profile name referenced by job requests.
    pub name: String,
    /// S3 endpoint URL (e.g. `https://s3.us-east-1.amazonaws.com`).
    pub endpoint: String,
    /// Bucket name.
    pub bucket: String,
    /// SigV4 signing region (e.g. `us-east-1` or `auto`).
    pub region: String,
    /// Use path-style URLs (`<endpoint>/<bucket>/<key>`) instead of
    /// virtual-hosted style.
    pub path_style: bool,
    /// Provider capability flags.
    pub capabilities: Capabilities,
    /// Credentials for signing requests.
    pub credentials: Credentials,
}

impl Profile {
    /// Validates the profile's required fields.
    pub fn validate(&self) -> Result<(), S3Error> {
        if self.name.trim().is_empty() {
            return Err(S3Error::InvalidConfig(
                "S3 profile name must not be empty".into(),
            ));
        }
        if self.endpoint.trim().is_empty() {
            return Err(S3Error::InvalidConfig(format!(
                "S3 profile {:?} has an empty endpoint",
                self.name
            )));
        }
        if self.bucket.trim().is_empty() {
            return Err(S3Error::InvalidConfig(format!(
                "S3 profile {:?} has an empty bucket",
                self.name
            )));
        }
        if self.region.trim().is_empty() {
            return Err(S3Error::InvalidConfig(format!(
                "S3 profile {:?} has an empty region",
                self.name
            )));
        }
        if self.credentials.access_key_id.trim().is_empty()
            || self.credentials.secret_access_key.trim().is_empty()
        {
            return Err(S3Error::InvalidConfig(format!(
                "S3 profile {:?} is missing access_key_id or secret_access_key",
                self.name
            )));
        }
        Ok(())
    }

    /// Validates that this profile can satisfy `require_no_clobber` at
    /// configuration time.
    pub fn validate_no_clobber_support(&self) -> Result<(), S3Error> {
        if !self.capabilities.if_none_match {
            return Err(S3Error::UnsupportedCapability(format!(
                "S3 profile {:?} declares if_none_match = false and cannot enforce no-clobber",
                self.name
            )));
        }
        Ok(())
    }
}

/// Transfer thresholds and HTTP timeouts for [`S3Client`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferConfig {
    /// Objects larger than this threshold (in bytes) use multipart upload.
    pub multipart_threshold: u64,
    /// Size of each multipart upload part (in bytes).
    pub multipart_part_size: u64,
    /// TCP/TLS connect timeout.
    pub connect_timeout: Duration,
    /// Per-HTTP-request global timeout.
    pub request_timeout: Duration,
    /// Bounded timeout for best-effort `AbortMultipartUpload` cleanup.
    pub abort_timeout: Duration,
    /// Whether to allow part sizes below 5 MiB (strictly for deterministic
    /// mock tests without allocating multi-megabyte buffers).
    pub allow_small_parts: bool,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self {
            multipart_threshold: DEFAULT_MULTIPART_PART_SIZE,
            multipart_part_size: DEFAULT_MULTIPART_PART_SIZE,
            connect_timeout: Duration::from_secs(20),
            request_timeout: Duration::from_secs(120),
            abort_timeout: Duration::from_secs(10),
            allow_small_parts: false,
        }
    }
}

impl TransferConfig {
    /// Validates threshold and part size invariants.
    pub fn validate(&self) -> Result<(), S3Error> {
        if self.multipart_part_size == 0 {
            return Err(S3Error::InvalidConfig(
                "multipart_part_size must be greater than zero".into(),
            ));
        }
        if !self.allow_small_parts && self.multipart_part_size < MIN_PRODUCTION_PART_SIZE {
            return Err(S3Error::InvalidConfig(format!(
                "multipart_part_size ({}) must be at least {} bytes",
                self.multipart_part_size, MIN_PRODUCTION_PART_SIZE
            )));
        }
        Ok(())
    }
}

/// Whether an upload refuses to overwrite an existing object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    /// Require `If-None-Match: *` so existing objects are never clobbered.
    #[default]
    NoClobber,
    /// Allow overwriting an existing object at the key.
    Overwrite,
}

/// Metadata returned by `HEAD` on an S3 object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectMeta {
    /// Object key.
    pub key: String,
    /// Server ETag header value.
    pub etag: String,
    /// `Content-Length` in bytes, when returned.
    pub content_length: Option<u64>,
    /// `Content-Type`, when returned.
    pub content_type: Option<String>,
    /// `x-amz-checksum-sha256` header, when returned.
    pub checksum_sha256: Option<String>,
    /// Lowercased `x-amz-meta-*` headers returned by the server.
    pub metadata: BTreeMap<String, String>,
}

/// Result of a verified `If-Match` download of an S3 source object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedObject {
    /// Object key downloaded.
    pub key: String,
    /// Verified ETag of the downloaded object.
    pub etag: String,
    /// Total bytes written.
    pub bytes: u64,
    /// SHA-256 hex digest of the downloaded bytes.
    pub sha256_hex: String,
}

/// Checksum recorded on a confirmed upload receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UploadChecksum {
    /// Whole-object SHA-256 for a single `PUT`.
    SingleSha256 {
        /// Base64 form (`x-amz-checksum-sha256`).
        base64: String,
        /// Lowercase hex form.
        hex: String,
    },
    /// Composite part checksum for a multipart upload (`<base64>-<part_count>`).
    MultipartCompositeSha256 {
        /// Formatted S3 composite checksum string.
        composite: String,
        /// Number of uploaded parts.
        part_count: usize,
    },
}

/// Receipt proving an object was published to S3.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadReceipt {
    /// Published object key.
    pub key: String,
    /// Server-assigned ETag.
    pub etag: String,
    /// Total bytes published.
    pub bytes: u64,
    /// Whether the object was uploaded via multipart upload.
    pub multipart: bool,
    /// Single-object or multipart composite checksum.
    pub checksum: UploadChecksum,
    /// True when the write response was lost and publication was confirmed via
    /// a follow-up `HEAD` verification.
    pub resolved_via_head: bool,
}

/// Typed errors returned by [`S3Client`] and state machines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum S3Error {
    /// Invalid profile, transfer configuration, or object key.
    InvalidConfig(String),
    /// Requested operation requires a provider capability the profile lacks
    /// (e.g. `If-None-Match: *` for no-clobber).
    UnsupportedCapability(String),
    /// `If-None-Match: *` rejected the write because an object already exists.
    PreconditionFailed {
        /// Target object key.
        key: String,
    },
    /// Source object was replaced or deleted after its ETag was captured
    /// (`If-Match` failed with 412 or 404).
    StaleSource {
        /// Source object key.
        key: String,
        /// ETag captured before execution.
        expected_etag: String,
        /// Current ETag if reported by the server.
        actual_etag: Option<String>,
    },
    /// Object was not found (HTTP 404).
    NotFound {
        /// Missing object key.
        key: String,
    },
    /// Operation was cancelled via [`rawmakase_cancel::Cancel`].
    Cancelled,
    /// Server returned an S3 error (either non-2xx or HTTP 200 `<Error>` XML).
    Service {
        /// HTTP status code.
        status: u16,
        /// Parsed XML `<Error>` details.
        error: ServiceError,
    },
    /// Write response was lost and follow-up `HEAD` could not confirm our
    /// object was published.
    AmbiguousWrite {
        /// Target object key.
        key: String,
        /// Diagnostic detail.
        reason: String,
    },
    /// Server returned a composite checksum that disagreed with ours.
    ChecksumMismatch {
        /// Expected checksum string.
        expected: String,
        /// Checksum returned by server.
        actual: String,
    },
    /// Source object exceeded the configured download size cap.
    DownloadTooLarge {
        /// Source object key.
        key: String,
        /// Observed or advertised size in bytes.
        size: u64,
        /// Configured cap in bytes.
        limit: u64,
    },
    /// Server returned malformed XML or missing required headers.
    InvalidResponse(String),
    /// Network or HTTP transport error.
    Transport(String),
    /// Local file I/O error while reading upload source or writing download.
    Io(String),
}

impl fmt::Display for S3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid S3 configuration: {msg}"),
            Self::UnsupportedCapability(msg) => write!(f, "unsupported S3 capability: {msg}"),
            Self::PreconditionFailed { key } => {
                write!(f, "S3 object {key:?} already exists (If-None-Match: *)")
            }
            Self::StaleSource {
                key,
                expected_etag,
                actual_etag,
            } => write!(
                f,
                "S3 source {key:?} changed (expected ETag {expected_etag}, actual {:?})",
                actual_etag
            ),
            Self::NotFound { key } => write!(f, "S3 object {key:?} not found"),
            Self::Cancelled => f.write_str("S3 operation cancelled"),
            Self::Service { status, error } => {
                write!(
                    f,
                    "S3 error (HTTP {status} {}): {}",
                    error.code, error.message
                )
            }
            Self::AmbiguousWrite { key, reason } => {
                write!(f, "S3 write to {key:?} is ambiguous: {reason}")
            }
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "S3 checksum mismatch: expected {expected}, got {actual}")
            }
            Self::DownloadTooLarge { key, size, limit } => {
                write!(
                    f,
                    "S3 object {key:?} ({size} bytes) exceeds download limit ({limit} bytes)"
                )
            }
            Self::InvalidResponse(msg) => write!(f, "invalid S3 response: {msg}"),
            Self::Transport(msg) => write!(f, "S3 transport error: {msg}"),
            Self::Io(msg) => write!(f, "S3 I/O error: {msg}"),
        }
    }
}

impl std::error::Error for S3Error {}

/// Validates an S3 object key before passing it to `rusty-s3`.
///
/// Rejects empty keys, leading `/`, control characters, keys longer than
/// [`MAX_KEY_BYTES`], and `.` or `..` path segments (which URL normalization
/// would collapse, potentially escaping the bucket in path-style URLs).
pub fn validate_key(key: &str) -> Result<(), S3Error> {
    if key.is_empty() {
        return Err(S3Error::InvalidConfig(
            "S3 object key must not be empty".into(),
        ));
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(S3Error::InvalidConfig(format!(
            "S3 object key exceeds {MAX_KEY_BYTES} bytes"
        )));
    }
    if key.starts_with('/') {
        return Err(S3Error::InvalidConfig(format!(
            "S3 object key {key:?} must not start with '/'"
        )));
    }
    if key.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(S3Error::InvalidConfig(
            "S3 object key must not contain control characters".into(),
        ));
    }
    if key.split('/').any(|seg| seg == "." || seg == "..") {
        return Err(S3Error::InvalidConfig(format!(
            "S3 object key {key:?} must not contain '.' or '..' segments"
        )));
    }
    Ok(())
}
