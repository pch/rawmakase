//! S3 HTTP client over `rusty-s3` (SigV4 signing) and `ureq` (TLS/HTTP).
use crate::checksum::{PartChecksum, SingleChecksum};
use crate::state::{
    META_COMPOSITE_SHA256, META_JOB_TOKEN, META_SINGLE_SHA256, MultipartMachine, SinglePutMachine,
};
use crate::xml::{
    CompleteResponse, build_complete_multipart_body, parse_complete_multipart,
    parse_create_multipart, parse_error_body,
};
use crate::{
    DownloadedObject, ObjectMeta, Profile, S3Error, TransferConfig, UploadReceipt, WritePolicy,
    validate_key,
};
use rawmakase_cancel::Cancel;
use rusty_s3::actions::{
    AbortMultipartUpload, CompleteMultipartUpload, CreateMultipartUpload, GetObject, HeadObject,
    PutObject, S3Action, UploadPart,
};
use rusty_s3::{Bucket, Credentials as RustyCredentials, UrlStyle};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

/// Lifetime of each presigned SigV4 request URL.
const SIGN_EXPIRES: Duration = Duration::from_secs(900);

/// Chunk size for streaming reads/writes with cancellation checks.
const STREAM_CHUNK: usize = 64 * 1024;

/// The slowest transfer rate, in bytes per second, a request carrying a body
/// is given time for on top of [`TransferConfig::request_timeout`]. ureq's
/// global timeout covers the whole body, so a fixed one would fail every
/// large object on a slow link however often it was retried.
const MIN_TRANSFER_RATE: u64 = 256 * 1024;

/// Policy-free S3 client bound to one administrator-configured [`Profile`].
#[derive(Clone)]
pub struct S3Client {
    profile: Profile,
    bucket: Bucket,
    credentials: RustyCredentials,
    transfer: TransferConfig,
    agent: ureq::Agent,
}

impl std::fmt::Debug for S3Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Client")
            .field("profile", &self.profile)
            .field("transfer", &self.transfer)
            .finish()
    }
}

impl S3Client {
    /// Builds a client for `profile` with `transfer` limits and timeouts.
    pub fn new(profile: Profile, transfer: TransferConfig) -> Result<Self, S3Error> {
        profile.validate()?;
        transfer.validate()?;
        let endpoint = profile.endpoint.parse().map_err(|e| {
            S3Error::InvalidConfig(format!("invalid S3 endpoint {:?}: {e}", profile.endpoint))
        })?;
        let style = if profile.path_style {
            UrlStyle::Path
        } else {
            UrlStyle::VirtualHost
        };
        let bucket = Bucket::new(
            endpoint,
            style,
            profile.bucket.clone(),
            profile.region.clone(),
        )
        .map_err(|e| S3Error::InvalidConfig(format!("invalid S3 bucket config: {e}")))?;
        let credentials = match &profile.credentials.session_token {
            Some(token) if !token.is_empty() => RustyCredentials::new_with_token(
                profile.credentials.access_key_id.clone(),
                profile.credentials.secret_access_key.clone(),
                token.clone(),
            ),
            _ => RustyCredentials::new(
                profile.credentials.access_key_id.clone(),
                profile.credentials.secret_access_key.clone(),
            ),
        };
        // A redirect is never followed: ureq would send a PUT on as a GET
        // without its body and take the new page's 2xx for a stored object,
        // and the presigned URL would go to another host. S3 itself answers
        // a wrong endpoint with a 301 and its own error, reported as such.
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_connect(Some(transfer.connect_timeout))
            .timeout_recv_response(Some(transfer.request_timeout))
            .timeout_global(Some(transfer.request_timeout))
            .http_status_as_error(false)
            .build();
        let agent = ureq::Agent::new_with_config(config);
        Ok(Self {
            profile,
            bucket,
            credentials,
            transfer,
            agent,
        })
    }

    /// The end-to-end timeout for a request whose body (sent or received)
    /// is at most `bytes` long.
    fn timeout_for(&self, bytes: u64) -> Duration {
        self.transfer
            .request_timeout
            .saturating_add(Duration::from_secs(bytes / MIN_TRANSFER_RATE))
    }

    /// The profile this client is bound to.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Validates at configuration or admission time that `policy` is supported
    /// by this profile's declared capabilities.
    pub fn validate_write_policy(&self, policy: WritePolicy) -> Result<(), S3Error> {
        if policy == WritePolicy::NoClobber && !self.profile.capabilities.if_none_match {
            return Err(S3Error::UnsupportedCapability(format!(
                "profile {:?} does not support If-None-Match: *, required for no-clobber writes",
                self.profile.name
            )));
        }
        Ok(())
    }

    /// Issues `HEAD` on `key` to capture its ETag, size, and custom metadata.
    pub fn head_object(&self, key: &str, cancel: Cancel<'_>) -> Result<ObjectMeta, S3Error> {
        validate_key(key)?;
        check_cancel(cancel)?;
        let action = HeadObject::new(&self.bucket, Some(&self.credentials), key);
        let url = action.sign(SIGN_EXPIRES);
        let resp = self
            .agent
            .head(url.as_str())
            .call()
            .map_err(|e| map_ureq_err(e, cancel))?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(S3Error::NotFound {
                key: key.to_string(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(S3Error::Service {
                status,
                error: parse_error_body(status, ""),
            });
        }
        parse_head_meta(key, &resp)
    }

    /// Downloads `key` into `writer`, requiring S3 to match `expected_etag` via
    /// `If-Match`.
    ///
    /// If the object was replaced or deleted after capture, returns
    /// [`S3Error::StaleSource`]. Checks `cancel` between streamed chunks and
    /// refuses payloads exceeding `max_bytes`.
    pub fn get_object_if_match(
        &self,
        key: &str,
        expected_etag: &str,
        writer: &mut dyn Write,
        max_bytes: u64,
        cancel: Cancel<'_>,
    ) -> Result<DownloadedObject, S3Error> {
        validate_key(key)?;
        if expected_etag.trim().is_empty() {
            return Err(S3Error::InvalidConfig(
                "expected ETag for If-Match download must not be empty".into(),
            ));
        }
        check_cancel(cancel)?;
        let mut action = GetObject::new(&self.bucket, Some(&self.credentials), key);
        action.headers_mut().insert("if-match", expected_etag);
        let url = action.sign(SIGN_EXPIRES);
        let resp = self
            .agent
            .get(url.as_str())
            .header("if-match", expected_etag)
            .config()
            .timeout_global(Some(self.timeout_for(max_bytes)))
            .build()
            .call()
            .map_err(|e| map_ureq_err(e, cancel))?;
        let status = resp.status().as_u16();
        if status == 412 || status == 404 {
            let actual_etag = header_str(&resp, "etag");
            return Err(S3Error::StaleSource {
                key: key.to_string(),
                expected_etag: expected_etag.to_string(),
                actual_etag,
            });
        }
        if !(200..300).contains(&status) {
            let body = read_error_body(resp);
            return Err(S3Error::Service {
                status,
                error: parse_error_body(status, &body),
            });
        }
        let actual_etag = header_str(&resp, "etag").unwrap_or_default();
        if !actual_etag.is_empty() && !etags_equal(expected_etag, &actual_etag) {
            return Err(S3Error::StaleSource {
                key: key.to_string(),
                expected_etag: expected_etag.to_string(),
                actual_etag: Some(actual_etag),
            });
        }
        let expected_len = header_u64(&resp, "content-length");
        if let Some(len) = expected_len
            && len > max_bytes
        {
            return Err(S3Error::DownloadTooLarge {
                key: key.to_string(),
                size: len,
                limit: max_bytes,
            });
        }
        let mut reader = resp.into_body().into_reader();
        let mut buf = vec![0u8; STREAM_CHUNK];
        let mut total = 0u64;
        let mut sha = Sha256::new();
        loop {
            check_cancel(cancel)?;
            let n = reader
                .read(&mut buf)
                .map_err(|e| S3Error::Transport(format!("reading S3 object {key}: {e}")))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max_bytes {
                return Err(S3Error::DownloadTooLarge {
                    key: key.to_string(),
                    size: total,
                    limit: max_bytes,
                });
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| S3Error::Io(format!("writing downloaded S3 object {key}: {e}")))?;
            sha.update(&buf[..n]);
        }
        if let Some(len) = expected_len
            && total != len
        {
            return Err(S3Error::Transport(format!(
                "truncated S3 download for {key}: expected {len} bytes, got {total}"
            )));
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&sha.finalize());
        Ok(DownloadedObject {
            key: key.to_string(),
            etag: if actual_etag.is_empty() {
                expected_etag.to_string()
            } else {
                actual_etag
            },
            bytes: total,
            sha256_hex: crate::checksum::encode_hex(&digest),
        })
    }

    /// Uploads `bytes` to `key` using either [`SinglePutMachine`] (when
    /// `bytes.len() <= multipart_threshold`) or [`MultipartMachine`] (when
    /// larger).
    pub fn upload_bytes(
        &self,
        key: &str,
        bytes: &[u8],
        content_type: &str,
        write_policy: WritePolicy,
        job_token: &str,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        validate_key(key)?;
        self.validate_write_policy(write_policy)?;
        check_cancel(cancel)?;
        let len = bytes.len() as u64;
        if len <= self.transfer.multipart_threshold {
            let checksum = SingleChecksum::of_bytes(bytes);
            let machine = SinglePutMachine::new(
                key.to_string(),
                content_type.to_string(),
                len,
                checksum,
                write_policy,
                self.profile.capabilities,
                job_token.to_string(),
            )?;
            self.run_single_put(machine, &mut io::Cursor::new(bytes), cancel)
        } else {
            let part_size = self.transfer.multipart_part_size as usize;
            let mut part_checksums = Vec::new();
            for chunk in bytes.chunks(part_size) {
                check_cancel(cancel)?;
                part_checksums.push(PartChecksum::of_bytes(chunk));
            }
            let machine = MultipartMachine::new(
                key.to_string(),
                content_type.to_string(),
                len,
                part_checksums,
                write_policy,
                self.profile.capabilities,
                job_token.to_string(),
            )?;
            self.run_multipart_from_slice(machine, bytes, part_size, cancel)
        }
    }

    /// Uploads the local file at `path` to `key` without loading the entire
    /// file into memory for multipart uploads.
    pub fn upload_file(
        &self,
        key: &str,
        path: &Path,
        content_type: &str,
        write_policy: WritePolicy,
        job_token: &str,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        validate_key(key)?;
        self.validate_write_policy(write_policy)?;
        check_cancel(cancel)?;
        let mut file = File::open(path)
            .map_err(|e| S3Error::Io(format!("opening {} for S3 upload: {e}", path.display())))?;
        let len = file
            .metadata()
            .map_err(|e| S3Error::Io(format!("stat {} for S3 upload: {e}", path.display())))?
            .len();
        if len <= self.transfer.multipart_threshold {
            let checksum = hash_file_single(&mut file, cancel)?;
            file.seek(SeekFrom::Start(0))
                .map_err(|e| S3Error::Io(format!("rewinding {}: {e}", path.display())))?;
            let machine = SinglePutMachine::new(
                key.to_string(),
                content_type.to_string(),
                len,
                checksum,
                write_policy,
                self.profile.capabilities,
                job_token.to_string(),
            )?;
            self.run_single_put(machine, &mut file, cancel)
        } else {
            let part_size = self.transfer.multipart_part_size;
            let part_checksums = hash_file_parts(&mut file, len, part_size, cancel)?;
            let machine = MultipartMachine::new(
                key.to_string(),
                content_type.to_string(),
                len,
                part_checksums,
                write_policy,
                self.profile.capabilities,
                job_token.to_string(),
            )?;
            self.run_multipart_from_file(machine, &mut file, part_size, cancel)
        }
    }

    fn run_single_put<R: Read>(
        &self,
        mut machine: SinglePutMachine,
        reader: &mut R,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        check_cancel(cancel).map_err(|_| machine.finish_cancelled())?;
        let checksum_b64 = machine.checksum().base64();
        let checksum_hex = machine.checksum().hex();
        machine.begin_send();
        let mut action = PutObject::new(&self.bucket, Some(&self.credentials), machine.key());
        let mut headers = vec![
            ("content-type", machine.content_type()),
            ("x-amz-checksum-algorithm", "SHA256"),
            ("x-amz-checksum-sha256", checksum_b64.as_str()),
            (META_JOB_TOKEN, machine.job_token()),
            (META_SINGLE_SHA256, checksum_hex.as_str()),
        ];
        if machine.write_policy() == WritePolicy::NoClobber {
            headers.push(("if-none-match", "*"));
        }
        for (name, value) in &headers {
            action.headers_mut().insert(*name, *value);
        }
        let url = action.sign(SIGN_EXPIRES);
        let mut req = self
            .agent
            .put(url.as_str())
            .header("content-length", machine.bytes_len().to_string())
            .config()
            .timeout_global(Some(self.timeout_for(machine.bytes_len())))
            .build();
        for (name, value) in &headers {
            req = req.header(*name, *value);
        }
        let mut cancelling = CancellingReader::new(reader.take(machine.bytes_len()), cancel);
        let send_result = req.send(ureq::SendBody::from_reader(&mut cancelling));
        let bytes_sent = cancelling.bytes_read();
        match send_result {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if (200..300).contains(&status) {
                    let etag = header_str(&resp, "etag").unwrap_or_default();
                    return Ok(machine.finish_published(etag, false));
                }
                if status == 412 {
                    return Err(machine.finish_precondition_failed());
                }
                let body = read_error_body(resp);
                // A server error doesn't prove the object wasn't stored:
                // S3 asks clients to retry these, and the body was sent.
                if status >= 500 {
                    machine.mark_ambiguous();
                    let error = parse_error_body(status, &body);
                    return self.resolve_single_put_via_head(
                        &mut machine,
                        format!("HTTP {status}: {error:?}"),
                        true,
                        cancel,
                    );
                }
                Err(machine.finish_failed(S3Error::Service {
                    status,
                    error: parse_error_body(status, &body),
                }))
            }
            Err(err) => {
                let body_sent = bytes_sent == machine.bytes_len();
                if cancel.is_cancelled() {
                    // Cancelled while waiting for the answer: the object may
                    // already be stored.
                    if body_sent {
                        return Err(machine.finish_failed(S3Error::AmbiguousWrite {
                            key: machine.key().to_string(),
                            reason: format!("cancelled after the whole PUT body was sent ({err})"),
                        }));
                    }
                    return Err(machine.finish_cancelled());
                }
                // If bytes were transmitted (or empty object PUT sent), the
                // server may have committed the object before the connection
                // dropped. Resolve via HEAD before declaring success or failure.
                if bytes_sent > 0 || machine.bytes_len() == 0 {
                    machine.mark_ambiguous();
                    return self.resolve_single_put_via_head(
                        &mut machine,
                        err.to_string(),
                        body_sent,
                        cancel,
                    );
                }
                Err(machine.finish_failed(map_ureq_err(err, cancel)))
            }
        }
    }

    fn resolve_single_put_via_head(
        &self,
        machine: &mut SinglePutMachine,
        original_err: String,
        body_sent: bool,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        match self.head_object(machine.key(), cancel) {
            Ok(meta) => {
                let token_matches =
                    meta.metadata.get(META_JOB_TOKEN).map(String::as_str) == Some(machine.job_token());
                let size_matches = meta.content_length == Some(machine.bytes_len());
                let checksum_matches = meta
                    .metadata
                    .get(META_SINGLE_SHA256)
                    .map(String::as_str)
                    == Some(machine.checksum().hex().as_str())
                    || meta.checksum_sha256.as_deref() == Some(machine.checksum().base64().as_str());
                if token_matches && size_matches && checksum_matches {
                    Ok(machine.finish_published(meta.etag, true))
                } else if machine.write_policy() == WritePolicy::NoClobber {
                    Err(machine.finish_precondition_failed())
                } else {
                    Err(machine.finish_failed(S3Error::AmbiguousWrite {
                        key: machine.key().to_string(),
                        reason: format!(
                            "PUT response was lost ({original_err}); HEAD found an object with non-matching identity"
                        ),
                    }))
                }
            }
            // With the whole body sent, S3 may still be committing it: not
            // there yet is not proof it never will be.
            Err(S3Error::NotFound { .. }) if body_sent => {
                Err(machine.finish_failed(S3Error::AmbiguousWrite {
                    key: machine.key().to_string(),
                    reason: format!(
                        "PUT response was lost ({original_err}) after the whole body was sent, and HEAD did not find the object yet"
                    ),
                }))
            }
            Err(S3Error::NotFound { .. }) => Err(machine.finish_failed(S3Error::Transport(
                format!(
                    "PUT was cut off ({original_err}) before its body was sent, and HEAD confirmed object was not published"
                ),
            ))),
            Err(S3Error::Cancelled) if body_sent => {
                Err(machine.finish_failed(S3Error::AmbiguousWrite {
                    key: machine.key().to_string(),
                    reason: format!(
                        "PUT response was lost ({original_err}) after the whole body was sent, and the job was cancelled before HEAD answered"
                    ),
                }))
            }
            Err(S3Error::Cancelled) => Err(machine.finish_cancelled()),
            Err(head_err) => Err(machine.finish_failed(S3Error::AmbiguousWrite {
                key: machine.key().to_string(),
                reason: format!(
                    "PUT response was lost ({original_err}) and HEAD resolution failed ({head_err})"
                ),
            })),
        }
    }

    fn run_multipart_from_slice(
        &self,
        machine: MultipartMachine,
        bytes: &[u8],
        part_size: usize,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        self.run_multipart(machine, cancel, |part_idx, cancel_part, send_fn| {
            let start = part_idx * part_size;
            let end = (start + part_size).min(bytes.len());
            let slice = &bytes[start..end];
            let mut cursor = io::Cursor::new(slice);
            send_fn(&mut cursor, slice.len() as u64, cancel_part)
        })
    }

    fn run_multipart_from_file(
        &self,
        machine: MultipartMachine,
        file: &mut File,
        part_size: u64,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        let total_len = machine.bytes_len();
        self.run_multipart(machine, cancel, |part_idx, cancel_part, send_fn| {
            let offset = part_idx as u64 * part_size;
            let len = part_size.min(total_len.saturating_sub(offset));
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| S3Error::Io(format!("seeking multipart offset {offset}: {e}")))?;
            let mut limited = file.take(len);
            send_fn(&mut limited, len, cancel_part)
        })
    }

    fn run_multipart<F>(
        &self,
        mut machine: MultipartMachine,
        cancel: Cancel<'_>,
        mut read_part: F,
    ) -> Result<UploadReceipt, S3Error>
    where
        F: FnMut(
            usize,
            Cancel<'_>,
            &mut dyn FnMut(&mut dyn Read, u64, Cancel<'_>) -> Result<String, S3Error>,
        ) -> Result<String, S3Error>,
    {
        if cancel.is_cancelled() {
            return Err(S3Error::Cancelled);
        }
        // Step 1: CreateMultipartUpload
        machine.begin_create();
        let upload_id = match self.create_multipart(&machine, cancel) {
            Ok(id) => id,
            Err(err) => {
                machine.begin_abort();
                return Err(err);
            }
        };
        machine.on_created(upload_id.clone());

        // Step 2: UploadPart for each part
        let part_count = machine.part_checksums().len();
        for idx in 0..part_count {
            if cancel.is_cancelled() {
                self.abort_machine(&mut machine);
                return Err(S3Error::Cancelled);
            }
            let part_number = (idx + 1) as u16;
            let part_checksum_b64 = machine.part_checksums()[idx].base64();
            let part_result = read_part(idx, cancel, &mut |reader, len, c| {
                self.upload_part(
                    machine.key(),
                    &upload_id,
                    part_number,
                    &part_checksum_b64,
                    reader,
                    len,
                    c,
                )
            });
            match part_result {
                Ok(etag) => machine.on_part_uploaded(part_number, etag),
                Err(err) => {
                    self.abort_machine(&mut machine);
                    return Err(err);
                }
            }
        }

        // Step 3: CompleteMultipartUpload
        if cancel.is_cancelled() {
            self.abort_machine(&mut machine);
            return Err(S3Error::Cancelled);
        }
        let upload_id = machine
            .begin_complete()
            .expect("multipart machine must be uploading parts before complete");
        let xml_body = build_complete_multipart_body(machine.completed_parts());
        let composite_str = machine.composite_checksum().formatted();
        let etags: Vec<&str> = machine
            .completed_parts()
            .iter()
            .map(|p| p.etag.as_str())
            .collect();
        let mut action = CompleteMultipartUpload::new(
            &self.bucket,
            Some(&self.credentials),
            machine.key(),
            &upload_id,
            etags.into_iter(),
        );
        let mut headers = vec![
            ("content-type", "application/xml"),
            ("x-amz-checksum-sha256", composite_str.as_str()),
            ("x-amz-checksum-type", "COMPOSITE"),
        ];
        if machine.write_policy() == WritePolicy::NoClobber {
            headers.push(("if-none-match", "*"));
        }
        for (name, value) in &headers {
            action.headers_mut().insert(*name, *value);
        }
        let url = action.sign(SIGN_EXPIRES);
        // S3 assembles the parts before it answers, which can take minutes
        // for a large object.
        let mut req = self
            .agent
            .post(url.as_str())
            .header("content-length", xml_body.len().to_string())
            .config()
            .timeout_global(Some(self.timeout_for(machine.bytes_len())))
            .build();
        for (name, value) in &headers {
            req = req.header(*name, *value);
        }
        let mut cursor = io::Cursor::new(xml_body.as_bytes());
        let mut cancelling = CancellingReader::new(&mut cursor, cancel);
        let send_result = req.send(ureq::SendBody::from_reader(&mut cancelling));
        let bytes_sent = cancelling.bytes_read();

        match send_result {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let resp_body = resp.body_mut().read_to_string().map_err(|e| {
                    S3Error::Transport(format!("reading CompleteMultipartUpload body: {e}"))
                });
                if status == 412 {
                    self.abort_machine(&mut machine);
                    return Err(S3Error::PreconditionFailed {
                        key: machine.key().to_string(),
                    });
                }
                if status >= 500 {
                    // As for a lost answer: S3 may have finished assembling
                    // the object before it failed to say so.
                    let text = resp_body.unwrap_or_default();
                    let error = parse_error_body(status, &text);
                    machine.mark_ambiguous();
                    return self.resolve_multipart_via_head(
                        &mut machine,
                        format!("HTTP {status}: {error:?}"),
                        cancel,
                    );
                }
                if !(200..300).contains(&status) {
                    let text = resp_body.unwrap_or_default();
                    self.abort_machine(&mut machine);
                    return Err(S3Error::Service {
                        status,
                        error: parse_error_body(status, &text),
                    });
                }
                let text = match resp_body {
                    Ok(t) => t,
                    Err(read_err) => {
                        machine.mark_ambiguous();
                        return self.resolve_multipart_via_head(
                            &mut machine,
                            read_err.to_string(),
                            cancel,
                        );
                    }
                };
                match parse_complete_multipart(&text) {
                    Ok(CompleteResponse::Completed {
                        etag,
                        checksum_sha256,
                    }) => {
                        // Some providers leave out the `-<parts>` suffix.
                        let composite_b64 = composite_str
                            .split_once('-')
                            .map_or(composite_str.as_str(), |(b64, _)| b64);
                        if let Some(returned) = checksum_sha256
                            && returned != composite_str
                            && returned != composite_b64
                        {
                            // The object is published, with other bytes than
                            // ours or a checksum we can't read: neither a
                            // success nor a write that never happened.
                            machine.mark_ambiguous();
                            return Err(S3Error::AmbiguousWrite {
                                key: machine.key().to_string(),
                                reason: format!(
                                    "CompleteMultipartUpload published the object with checksum {returned}, expected {composite_str}"
                                ),
                            });
                        }
                        Ok(machine.finish_published(etag, false))
                    }
                    Ok(CompleteResponse::Error(err)) => {
                        // S3 returned HTTP 200 with an <Error> body.
                        self.abort_machine(&mut machine);
                        Err(S3Error::Service {
                            status: 200,
                            error: err,
                        })
                    }
                    // S3 sends 200 before it knows the outcome; a body we
                    // can't read leaves the outcome open.
                    Err(parse_err) => {
                        machine.mark_ambiguous();
                        self.resolve_multipart_via_head(&mut machine, parse_err.to_string(), cancel)
                    }
                }
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    // Once the completion was sent, aborting could race S3
                    // assembling the object.
                    if bytes_sent == xml_body.len() as u64 {
                        machine.mark_ambiguous();
                        return Err(S3Error::AmbiguousWrite {
                            key: machine.key().to_string(),
                            reason: format!(
                                "cancelled after CompleteMultipartUpload was sent ({err})"
                            ),
                        });
                    }
                    self.abort_machine(&mut machine);
                    return Err(S3Error::Cancelled);
                }
                if bytes_sent > 0 {
                    machine.mark_ambiguous();
                    return self.resolve_multipart_via_head(&mut machine, err.to_string(), cancel);
                }
                self.abort_machine(&mut machine);
                Err(map_ureq_err(err, cancel))
            }
        }
    }

    fn resolve_multipart_via_head(
        &self,
        machine: &mut MultipartMachine,
        original_err: String,
        cancel: Cancel<'_>,
    ) -> Result<UploadReceipt, S3Error> {
        let composite_str = machine.composite_checksum().formatted();
        match self.head_object(machine.key(), cancel) {
            Ok(meta) => {
                let token_matches = meta.metadata.get(META_JOB_TOKEN).map(String::as_str)
                    == Some(machine.job_token());
                let size_matches = meta.content_length == Some(machine.bytes_len());
                let checksum_matches = meta.metadata.get(META_COMPOSITE_SHA256).map(String::as_str)
                    == Some(composite_str.as_str())
                    || meta.checksum_sha256.as_deref() == Some(composite_str.as_str());
                if token_matches && size_matches && checksum_matches {
                    Ok(machine.finish_published(meta.etag, true))
                } else if machine.write_policy() == WritePolicy::NoClobber {
                    // Under NoClobber, an existing foreign object proves our
                    // completion cannot win, so aborting the multipart upload
                    // is safe.
                    self.abort_machine(machine);
                    Err(S3Error::PreconditionFailed {
                        key: machine.key().to_string(),
                    })
                } else {
                    // Under Overwrite, S3 still serves the previous object
                    // while CompleteMultipartUpload is assembling; aborting
                    // now could race an in-flight completion.
                    Err(S3Error::AmbiguousWrite {
                        key: machine.key().to_string(),
                        reason: format!(
                            "CompleteMultipartUpload response was lost ({original_err}); HEAD found an object with non-matching identity"
                        ),
                    })
                }
            }
            // The completion request was sent and may still be assembling
            // the object; aborting now could race it, so the upload is left
            // to the bucket's lifecycle rule.
            Err(S3Error::NotFound { .. }) => Err(S3Error::AmbiguousWrite {
                key: machine.key().to_string(),
                reason: format!(
                    "CompleteMultipartUpload response was lost ({original_err}) and HEAD did not find the object yet"
                ),
            }),
            // The completion was sent: cancelling the lookup leaves the
            // outcome open, and aborting could race it.
            Err(S3Error::Cancelled) => Err(S3Error::AmbiguousWrite {
                key: machine.key().to_string(),
                reason: format!(
                    "CompleteMultipartUpload response was lost ({original_err}) and the job was cancelled before HEAD answered"
                ),
            }),
            Err(head_err) => Err(S3Error::AmbiguousWrite {
                key: machine.key().to_string(),
                reason: format!(
                    "CompleteMultipartUpload response was lost ({original_err}) and HEAD resolution failed ({head_err})"
                ),
            }),
        }
    }

    fn create_multipart(
        &self,
        machine: &MultipartMachine,
        cancel: Cancel<'_>,
    ) -> Result<String, S3Error> {
        check_cancel(cancel)?;
        let composite_str = machine.composite_checksum().formatted();
        let mut action =
            CreateMultipartUpload::new(&self.bucket, Some(&self.credentials), machine.key());
        let headers = [
            ("content-type", machine.content_type()),
            ("x-amz-checksum-algorithm", "SHA256"),
            ("x-amz-checksum-type", "COMPOSITE"),
            (META_JOB_TOKEN, machine.job_token()),
            (META_COMPOSITE_SHA256, composite_str.as_str()),
        ];
        for (name, value) in headers {
            action.headers_mut().insert(name, value);
        }
        let url = action.sign(SIGN_EXPIRES);
        let mut req = self.agent.post(url.as_str()).header("content-length", "0");
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let mut resp = req.send_empty().map_err(|e| map_ureq_err(e, cancel))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| S3Error::Transport(format!("reading CreateMultipartUpload body: {e}")))?;
        if !(200..300).contains(&status) {
            return Err(S3Error::Service {
                status,
                error: parse_error_body(status, &body),
            });
        }
        parse_create_multipart(&body)
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_part(
        &self,
        key: &str,
        upload_id: &str,
        part_number: u16,
        part_checksum_b64: &str,
        reader: &mut dyn Read,
        len: u64,
        cancel: Cancel<'_>,
    ) -> Result<String, S3Error> {
        check_cancel(cancel)?;
        let mut action = UploadPart::new(
            &self.bucket,
            Some(&self.credentials),
            key,
            part_number,
            upload_id,
        );
        action
            .headers_mut()
            .insert("x-amz-checksum-algorithm", "SHA256");
        action
            .headers_mut()
            .insert("x-amz-checksum-sha256", part_checksum_b64);
        let url = action.sign(SIGN_EXPIRES);
        let mut cancelling = CancellingReader::new(reader, cancel);
        let resp = self
            .agent
            .put(url.as_str())
            .header("content-length", len.to_string())
            .header("x-amz-checksum-algorithm", "SHA256")
            .header("x-amz-checksum-sha256", part_checksum_b64)
            .config()
            .timeout_global(Some(self.timeout_for(len)))
            .build()
            .send(ureq::SendBody::from_reader(&mut cancelling))
            .map_err(|e| map_ureq_err(e, cancel))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let body = read_error_body(resp);
            return Err(S3Error::Service {
                status,
                error: parse_error_body(status, &body),
            });
        }
        header_str(&resp, "etag").ok_or_else(|| {
            S3Error::InvalidResponse(format!("UploadPart {part_number} missing ETag header"))
        })
    }

    /// Best-effort `AbortMultipartUpload` transition, run even when the parent
    /// job was cancelled so uploaded parts are not leaked in the bucket.
    fn abort_machine(&self, machine: &mut MultipartMachine) {
        let Some(upload_id) = machine.begin_abort() else {
            return;
        };
        let action = AbortMultipartUpload::new(
            &self.bucket,
            Some(&self.credentials),
            machine.key(),
            &upload_id,
        );
        let url = action.sign(SIGN_EXPIRES);
        let abort_agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .max_redirects(0)
                .timeout_connect(Some(self.transfer.abort_timeout))
                .timeout_global(Some(self.transfer.abort_timeout))
                .http_status_as_error(false)
                .build(),
        );
        let _ = abort_agent.delete(url.as_str()).call();
        machine.finish_aborted();
    }
}

/// Reader adapter that checks [`Cancel`] before every read and records how many
/// bytes were pulled into the HTTP transport.
struct CancellingReader<'a, R> {
    inner: R,
    cancel: Cancel<'a>,
    read: u64,
}

impl<'a, R> CancellingReader<'a, R> {
    fn new(inner: R, cancel: Cancel<'a>) -> Self {
        Self {
            inner,
            cancel,
            read: 0,
        }
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }
}

impl<R: Read> Read for CancellingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled"));
        }
        let limit = buf.len().min(STREAM_CHUNK);
        let n = self.inner.read(&mut buf[..limit])?;
        self.read = self.read.saturating_add(n as u64);
        Ok(n)
    }
}

fn check_cancel(cancel: Cancel<'_>) -> Result<(), S3Error> {
    if cancel.is_cancelled() {
        Err(S3Error::Cancelled)
    } else {
        Ok(())
    }
}

fn map_ureq_err(err: ureq::Error, cancel: Cancel<'_>) -> S3Error {
    if cancel.is_cancelled() {
        S3Error::Cancelled
    } else {
        S3Error::Transport(err.to_string())
    }
}

fn header_str<T>(resp: &ureq::http::Response<T>, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
}

fn header_u64<T>(resp: &ureq::http::Response<T>, name: &str) -> Option<u64> {
    header_str(resp, name)?.parse().ok()
}

fn read_error_body(mut resp: ureq::http::Response<ureq::Body>) -> String {
    let mut text = String::new();
    let _ = resp
        .body_mut()
        .as_reader()
        .take(64 * 1024)
        .read_to_string(&mut text);
    text
}

fn parse_head_meta<T>(key: &str, resp: &ureq::http::Response<T>) -> Result<ObjectMeta, S3Error> {
    let etag = header_str(resp, "etag").ok_or_else(|| {
        S3Error::InvalidResponse(format!("HEAD {key} response missing ETag header"))
    })?;
    let content_length = header_u64(resp, "content-length");
    let content_type = header_str(resp, "content-type");
    let checksum_sha256 = header_str(resp, "x-amz-checksum-sha256");
    let mut metadata = BTreeMap::new();
    for (name, value) in resp.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower.starts_with("x-amz-meta-")
            && let Ok(val) = value.to_str()
        {
            metadata.insert(lower, val.trim().to_string());
        }
    }
    Ok(ObjectMeta {
        key: key.to_string(),
        etag,
        content_length,
        content_type,
        checksum_sha256,
        metadata,
    })
}

fn etags_equal(a: &str, b: &str) -> bool {
    a.trim().trim_matches('"') == b.trim().trim_matches('"')
}

fn hash_file_single(file: &mut File, cancel: Cancel<'_>) -> Result<SingleChecksum, S3Error> {
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK];
    loop {
        check_cancel(cancel)?;
        let n = file
            .read(&mut buf)
            .map_err(|e| S3Error::Io(format!("hashing file for S3 PUT: {e}")))?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    let mut raw = [0u8; 32];
    raw.copy_from_slice(&sha.finalize());
    Ok(SingleChecksum::from_raw(raw))
}

fn hash_file_parts(
    file: &mut File,
    total_len: u64,
    part_size: u64,
    cancel: Cancel<'_>,
) -> Result<Vec<PartChecksum>, S3Error> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| S3Error::Io(format!("rewinding file for multipart hash: {e}")))?;
    let part_count = total_len.div_ceil(part_size) as usize;
    if part_count == 0 || part_count > 10_000 {
        return Err(S3Error::InvalidConfig(format!(
            "object size {total_len} with part size {part_size} requires {part_count} parts (max 10000)"
        )));
    }
    let mut parts = Vec::with_capacity(part_count);
    let mut buf = vec![0u8; STREAM_CHUNK];
    let mut remaining = total_len;
    while remaining > 0 {
        let mut part_rem = part_size.min(remaining);
        let mut sha = Sha256::new();
        while part_rem > 0 {
            check_cancel(cancel)?;
            let want = (part_rem as usize).min(buf.len());
            let n = file
                .read(&mut buf[..want])
                .map_err(|e| S3Error::Io(format!("hashing file part for S3 multipart: {e}")))?;
            if n == 0 {
                return Err(S3Error::Io(
                    "file shrank while hashing parts for S3 multipart upload".into(),
                ));
            }
            sha.update(&buf[..n]);
            part_rem -= n as u64;
            remaining -= n as u64;
        }
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&sha.finalize());
        parts.push(PartChecksum::of_bytes_raw(raw));
    }
    Ok(parts)
}
