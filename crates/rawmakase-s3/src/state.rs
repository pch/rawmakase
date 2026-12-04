//! Explicit upload state machines for single `PUT` and multipart uploads.
//!
//! Keeping single-object `PUT` and multipart uploads as separate state machines
//! ensures:
//! - single `PUT` validates whole-object SHA-256 (`SingleChecksum`),
//! - multipart uploads validate composite part checksums
//!   (`MultipartCompositeChecksum`) and never compare them against whole-object
//!   SHA-256,
//! - failed or cancelled multipart uploads transition through an explicit
//!   `Aborting` state, and
//! - lost responses on either path transition through `ResolvingAmbiguous`
//!   (`HEAD` verification) before declaring an upload published or failed.
use crate::checksum::{MultipartCompositeChecksum, PartChecksum, SingleChecksum};
use crate::xml::CompletedPart;
use crate::{Capabilities, S3Error, UploadChecksum, UploadReceipt, WritePolicy};

/// Metadata header recording the job's identity (the same for a resubmitted
/// identical job) for lost-response `HEAD` disambiguation.
pub const META_JOB_TOKEN: &str = "x-amz-meta-rawmakase-job";
/// Metadata header recording the whole-object SHA-256 hex for single `PUT`.
pub const META_SINGLE_SHA256: &str = "x-amz-meta-rawmakase-sha256";
/// Metadata header recording the composite part checksum for multipart uploads.
pub const META_COMPOSITE_SHA256: &str = "x-amz-meta-rawmakase-composite-sha256";

/// State of a single-object `PUT` upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SinglePutState {
    /// Validated against capabilities and ready to transmit.
    Ready,
    /// `PUT` request is being transmitted.
    Sending,
    /// `PUT` hit an ambiguous transport failure after transmission; awaiting
    /// `HEAD` verification.
    ResolvingAmbiguous,
    /// Upload confirmed published (directly or via `HEAD` verification).
    Published,
    /// Upload refused by `If-None-Match: *` because an object already exists.
    PreconditionFailed,
    /// Upload stopped by caller cancellation.
    Cancelled,
    /// Upload failed definitively.
    Failed,
}

/// Explicit state machine for a single-object `PUT` upload.
#[derive(Clone, Debug)]
pub struct SinglePutMachine {
    key: String,
    content_type: String,
    bytes_len: u64,
    checksum: SingleChecksum,
    write_policy: WritePolicy,
    job_token: String,
    state: SinglePutState,
}

impl SinglePutMachine {
    /// Creates a validated single-`PUT` state machine, refusing `NoClobber`
    /// when `capabilities` does not advertise `If-None-Match: *`.
    pub fn new(
        key: String,
        content_type: String,
        bytes_len: u64,
        checksum: SingleChecksum,
        write_policy: WritePolicy,
        capabilities: Capabilities,
        job_token: String,
    ) -> Result<Self, S3Error> {
        if write_policy == WritePolicy::NoClobber && !capabilities.if_none_match {
            return Err(S3Error::UnsupportedCapability(
                "no-clobber requires If-None-Match: * support, which this S3 profile disables"
                    .into(),
            ));
        }
        Ok(Self {
            key,
            content_type,
            bytes_len,
            checksum,
            write_policy,
            job_token,
            state: SinglePutState::Ready,
        })
    }

    /// Current state of the upload.
    pub fn state(&self) -> &SinglePutState {
        &self.state
    }

    /// Object key being written.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Content-Type header value.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// Expected payload byte length.
    pub fn bytes_len(&self) -> u64 {
        self.bytes_len
    }

    /// Whole-object SHA-256 checksum.
    pub fn checksum(&self) -> &SingleChecksum {
        &self.checksum
    }

    /// Write policy (`NoClobber` or `Overwrite`).
    pub fn write_policy(&self) -> WritePolicy {
        self.write_policy
    }

    /// The job's identity stored in object metadata. It is the same for
    /// the same job resubmitted, so a lost response resolved by `HEAD`
    /// accepts an identical earlier upload of the same bytes as this one.
    pub fn job_token(&self) -> &str {
        &self.job_token
    }

    /// Marks the request as in-flight.
    pub(crate) fn begin_send(&mut self) {
        debug_assert_eq!(self.state, SinglePutState::Ready);
        self.state = SinglePutState::Sending;
    }

    /// Transitions to ambiguous-response resolution after a transport error.
    pub(crate) fn mark_ambiguous(&mut self) {
        debug_assert_eq!(self.state, SinglePutState::Sending);
        self.state = SinglePutState::ResolvingAmbiguous;
    }

    /// Marks the upload as confirmed published and returns its receipt.
    pub(crate) fn finish_published(
        &mut self,
        etag: String,
        resolved_via_head: bool,
    ) -> UploadReceipt {
        self.state = SinglePutState::Published;
        UploadReceipt {
            key: self.key.clone(),
            etag,
            bytes: self.bytes_len,
            multipart: false,
            checksum: UploadChecksum::SingleSha256 {
                base64: self.checksum.base64(),
                hex: self.checksum.hex(),
            },
            resolved_via_head,
        }
    }

    pub(crate) fn finish_precondition_failed(&mut self) -> S3Error {
        self.state = SinglePutState::PreconditionFailed;
        S3Error::PreconditionFailed {
            key: self.key.clone(),
        }
    }

    pub(crate) fn finish_cancelled(&mut self) -> S3Error {
        self.state = SinglePutState::Cancelled;
        S3Error::Cancelled
    }

    pub(crate) fn finish_failed(&mut self, err: S3Error) -> S3Error {
        self.state = SinglePutState::Failed;
        err
    }
}

/// State of a multipart upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MultipartState {
    /// Validated against capabilities and part checksums computed.
    Init,
    /// `CreateMultipartUpload` in flight.
    Creating,
    /// Uploading parts sequentially (`next_part` is 1-based).
    UploadingParts {
        /// Server-assigned upload identifier.
        upload_id: String,
        /// Next 1-based part number to transmit.
        next_part: u16,
    },
    /// `CompleteMultipartUpload` in flight.
    Completing {
        /// Server-assigned upload identifier.
        upload_id: String,
    },
    /// `CompleteMultipartUpload` lost its response; awaiting `HEAD`
    /// verification before declaring published or aborting.
    ResolvingAmbiguous {
        /// Server-assigned upload identifier.
        upload_id: String,
    },
    /// Upload confirmed published.
    Published,
    /// Sending `AbortMultipartUpload` to release uploaded parts.
    Aborting {
        /// Server-assigned upload identifier.
        upload_id: String,
    },
    /// Multipart upload aborted (either after failure, precondition conflict,
    /// or cancellation).
    Aborted,
    /// Failed before `CreateMultipartUpload` produced an upload ID.
    FailedBeforeCreate,
}

/// Explicit state machine for a multipart upload.
#[derive(Clone, Debug)]
pub struct MultipartMachine {
    key: String,
    content_type: String,
    bytes_len: u64,
    part_checksums: Vec<PartChecksum>,
    composite: MultipartCompositeChecksum,
    completed_parts: Vec<CompletedPart>,
    write_policy: WritePolicy,
    job_token: String,
    state: MultipartState,
}

impl MultipartMachine {
    /// Creates a validated multipart state machine from precomputed per-part
    /// checksums, refusing `NoClobber` when `capabilities.if_none_match` is
    /// false.
    pub fn new(
        key: String,
        content_type: String,
        bytes_len: u64,
        part_checksums: Vec<PartChecksum>,
        write_policy: WritePolicy,
        capabilities: Capabilities,
        job_token: String,
    ) -> Result<Self, S3Error> {
        if write_policy == WritePolicy::NoClobber && !capabilities.if_none_match {
            return Err(S3Error::UnsupportedCapability(
                "no-clobber requires If-None-Match: * support, which this S3 profile disables"
                    .into(),
            ));
        }
        if part_checksums.is_empty() || part_checksums.len() > 10_000 {
            return Err(S3Error::InvalidConfig(format!(
                "multipart upload requires 1..=10000 parts, got {}",
                part_checksums.len()
            )));
        }
        let composite =
            MultipartCompositeChecksum::from_parts(&part_checksums).ok_or_else(|| {
                S3Error::InvalidConfig("multipart upload requires at least one part".into())
            })?;
        Ok(Self {
            key,
            content_type,
            bytes_len,
            part_checksums,
            composite,
            completed_parts: Vec::new(),
            write_policy,
            job_token,
            state: MultipartState::Init,
        })
    }

    /// Current state of the multipart upload.
    pub fn state(&self) -> &MultipartState {
        &self.state
    }

    /// Object key being written.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Content-Type header value.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// Total object byte length across all parts.
    pub fn bytes_len(&self) -> u64 {
        self.bytes_len
    }

    /// Composite SHA-256 checksum across all parts.
    pub fn composite_checksum(&self) -> &MultipartCompositeChecksum {
        &self.composite
    }

    /// Precomputed per-part checksums in 1-based order.
    pub fn part_checksums(&self) -> &[PartChecksum] {
        &self.part_checksums
    }

    /// Write policy (`NoClobber` or `Overwrite`).
    pub fn write_policy(&self) -> WritePolicy {
        self.write_policy
    }

    /// The job's identity stored in object metadata. It is the same for
    /// the same job resubmitted, so a lost response resolved by `HEAD`
    /// accepts an identical earlier upload of the same bytes as this one.
    pub fn job_token(&self) -> &str {
        &self.job_token
    }

    pub(crate) fn completed_parts(&self) -> &[CompletedPart] {
        &self.completed_parts
    }

    pub(crate) fn begin_create(&mut self) {
        debug_assert_eq!(self.state, MultipartState::Init);
        self.state = MultipartState::Creating;
    }

    pub(crate) fn on_created(&mut self, upload_id: String) {
        debug_assert_eq!(self.state, MultipartState::Creating);
        self.state = MultipartState::UploadingParts {
            upload_id,
            next_part: 1,
        };
    }

    pub(crate) fn on_part_uploaded(&mut self, part_number: u16, etag: String) {
        let checksum_sha256 = self.part_checksums[usize::from(part_number - 1)].base64();
        self.completed_parts.push(CompletedPart {
            part_number,
            etag,
            checksum_sha256,
        });
        if let MultipartState::UploadingParts {
            upload_id,
            next_part,
        } = &mut self.state
        {
            let _ = upload_id;
            *next_part = part_number.saturating_add(1);
        }
    }

    pub(crate) fn begin_complete(&mut self) -> Option<String> {
        let upload_id = match &self.state {
            MultipartState::UploadingParts { upload_id, .. } => upload_id.clone(),
            _ => return None,
        };
        self.state = MultipartState::Completing {
            upload_id: upload_id.clone(),
        };
        Some(upload_id)
    }

    pub(crate) fn mark_ambiguous(&mut self) -> Option<String> {
        let upload_id = match &self.state {
            MultipartState::Completing { upload_id } => upload_id.clone(),
            _ => return None,
        };
        self.state = MultipartState::ResolvingAmbiguous {
            upload_id: upload_id.clone(),
        };
        Some(upload_id)
    }

    pub(crate) fn begin_abort(&mut self) -> Option<String> {
        let upload_id = match &self.state {
            MultipartState::UploadingParts { upload_id, .. }
            | MultipartState::Completing { upload_id }
            | MultipartState::ResolvingAmbiguous { upload_id } => upload_id.clone(),
            _ => {
                self.state = MultipartState::FailedBeforeCreate;
                return None;
            }
        };
        self.state = MultipartState::Aborting {
            upload_id: upload_id.clone(),
        };
        Some(upload_id)
    }

    pub(crate) fn finish_aborted(&mut self) {
        self.state = MultipartState::Aborted;
    }

    pub(crate) fn finish_published(
        &mut self,
        etag: String,
        resolved_via_head: bool,
    ) -> UploadReceipt {
        self.state = MultipartState::Published;
        UploadReceipt {
            key: self.key.clone(),
            etag,
            bytes: self.bytes_len,
            multipart: true,
            checksum: UploadChecksum::MultipartCompositeSha256 {
                composite: self.composite.formatted(),
                part_count: self.composite.part_count(),
            },
            resolved_via_head,
        }
    }
}
