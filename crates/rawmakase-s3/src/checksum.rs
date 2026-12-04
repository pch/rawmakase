//! Checksum calculations for single-object and multipart S3 transfers.
//!
//! Single-object uploads use the whole-object SHA-256 digest. Multipart uploads
//! use S3's composite part checksum: the base64-encoded SHA-256 of the
//! concatenated raw 32-byte SHA-256 digests of every part in order, suffixed
//! with `"-<part_count>"`. The two types are distinct so a multipart composite
//! checksum is never compared against a whole-object SHA-256.
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256};

/// Whole-object SHA-256 checksum for a single `PUT` object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleChecksum {
    raw: [u8; 32],
}

impl SingleChecksum {
    /// Computes the SHA-256 checksum of `bytes`.
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&digest);
        Self { raw }
    }

    /// Creates a checksum from an already-computed 32-byte SHA-256 digest.
    pub fn from_raw(raw: [u8; 32]) -> Self {
        Self { raw }
    }

    /// The raw 32-byte digest.
    pub fn raw(&self) -> &[u8; 32] {
        &self.raw
    }

    /// Base64-encoded digest as carried in `x-amz-checksum-sha256`.
    pub fn base64(&self) -> String {
        BASE64.encode(self.raw)
    }

    /// Lowercase hex digest for metadata and audit logs.
    pub fn hex(&self) -> String {
        encode_hex(&self.raw)
    }
}

/// Per-part SHA-256 digest for one `UploadPart` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartChecksum {
    raw: [u8; 32],
}

impl PartChecksum {
    /// Computes the SHA-256 checksum of a single part's bytes.
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&digest);
        Self { raw }
    }

    /// Creates a part checksum from an already-computed 32-byte SHA-256 digest.
    pub fn of_bytes_raw(raw: [u8; 32]) -> Self {
        Self { raw }
    }

    /// The raw 32-byte digest.
    pub fn raw(&self) -> &[u8; 32] {
        &self.raw
    }

    /// Base64-encoded digest as carried in `x-amz-checksum-sha256` and
    /// `<ChecksumSHA256>`.
    pub fn base64(&self) -> String {
        BASE64.encode(self.raw)
    }
}

/// S3 composite SHA-256 checksum of a multipart upload:
/// `base64(SHA256(part_1_sha256 || ... || part_n_sha256)) + "-" + part_count`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartCompositeChecksum {
    /// Raw SHA-256 of the concatenated raw part digests.
    raw: [u8; 32],
    /// Number of parts in the upload.
    part_count: usize,
}

impl MultipartCompositeChecksum {
    /// Computes the S3 composite checksum from ordered part checksums.
    ///
    /// Returns `None` if `parts` is empty.
    pub fn from_parts(parts: &[PartChecksum]) -> Option<Self> {
        if parts.is_empty() {
            return None;
        }
        let mut hasher = Sha256::new();
        for part in parts {
            hasher.update(part.raw());
        }
        let digest = hasher.finalize();
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&digest);
        Some(Self {
            raw,
            part_count: parts.len(),
        })
    }

    /// The S3 composite header/XML form: `<base64>-<part_count>`.
    pub fn formatted(&self) -> String {
        format!("{}-{}", BASE64.encode(self.raw), self.part_count)
    }

    /// The number of parts covered by this composite checksum.
    pub fn part_count(&self) -> usize {
        self.part_count
    }
}

/// Encodes `bytes` as lowercase hexadecimal.
pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
