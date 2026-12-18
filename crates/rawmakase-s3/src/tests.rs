//! Deterministic mock-HTTP tests for `rawmakase-s3`.
use crate::checksum::{MultipartCompositeChecksum, PartChecksum, SingleChecksum};
use crate::{
    Capabilities, Credentials, META_COMPOSITE_SHA256, META_JOB_TOKEN, META_SINGLE_SHA256, Profile,
    S3Client, S3Error, TransferConfig, UploadChecksum, UploadReceipt, WritePolicy, validate_key,
};
use rawmakase_cancel::Cancel;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

enum MockReply {
    Http {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// Drops the TCP connection immediately after reading the request,
    /// simulating a lost HTTP response after send.
    DropConnection,
}

type Handler = Box<dyn Fn(&RecordedRequest, usize) -> MockReply + Send + Sync>;

struct MockServer {
    endpoint: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(
        handler: impl Fn(&RecordedRequest, usize) -> MockReply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Arc<Handler> = Arc::new(Box::new(handler));

        let reqs = Arc::clone(&requests);
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut seq = 0usize;
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        if let Some(req) = read_http_request(&stream) {
                            let idx = seq;
                            seq += 1;
                            reqs.lock().unwrap().push(req.clone());
                            let reply = handler(&req, idx);
                            write_reply(stream, reply);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            endpoint: format!("http://{addr}"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut start_line = String::new();
    if reader.read_line(&mut start_line).ok()? == 0 {
        return None;
    }
    let mut parts = start_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        let mut out = Vec::new();
        loop {
            let mut size_line = String::new();
            reader.read_line(&mut size_line).ok()?;
            let size = usize::from_str_radix(size_line.trim(), 16).ok()?;
            if size == 0 {
                let mut trailer = String::new();
                let _ = reader.read_line(&mut trailer);
                break;
            }
            let mut chunk = vec![0u8; size];
            reader.read_exact(&mut chunk).ok()?;
            out.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).ok()?;
        }
        out
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).ok()?;
        buf
    } else {
        Vec::new()
    };
    Some(RecordedRequest {
        method,
        target,
        headers,
        body,
    })
}

fn write_reply(mut stream: TcpStream, reply: MockReply) {
    match reply {
        MockReply::DropConnection => {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            drop(stream);
        }
        MockReply::Http {
            status,
            headers,
            body,
        } => {
            let reason = match status {
                200 => "OK",
                204 => "No Content",
                404 => "Not Found",
                412 => "Precondition Failed",
                500 => "Internal Server Error",
                _ => "Status",
            };
            let mut resp = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
            let has_cl = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
            for (k, v) in headers {
                resp.push_str(&format!("{k}: {v}\r\n"));
            }
            if !has_cl {
                resp.push_str(&format!("Content-Length: {}\r\n", body.len()));
            }
            resp.push_str("\r\n");
            let _ = stream.write_all(resp.as_bytes());
            if !body.is_empty() {
                let _ = stream.write_all(&body);
            }
            let _ = stream.flush();
        }
    }
}

fn test_profile(endpoint: &str, if_none_match: bool) -> Profile {
    Profile {
        name: "archive".into(),
        endpoint: endpoint.into(),
        bucket: "photos".into(),
        region: "us-east-1".into(),
        path_style: true,
        capabilities: Capabilities { if_none_match },
        credentials: Credentials {
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "super-secret-value".into(),
            session_token: Some("session-secret-token".into()),
        },
    }
}

fn small_transfer(threshold: u64, part_size: u64) -> TransferConfig {
    TransferConfig {
        multipart_threshold: threshold,
        multipart_part_size: part_size,
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
        abort_timeout: Duration::from_secs(5),
        allow_small_parts: true,
    }
}

#[test]
fn credentials_debug_redacts_secrets_and_keys_are_validated() {
    let profile = test_profile("http://127.0.0.1:9000", true);
    let debug = format!("{profile:?}");
    assert!(debug.contains("AKIAEXAMPLE"), "{debug}");
    assert!(!debug.contains("super-secret-value"), "{debug}");
    assert!(!debug.contains("session-secret-token"), "{debug}");

    assert!(validate_key("renders/2026/photo.jpg").is_ok());
    assert!(validate_key("").is_err());
    assert!(validate_key("/leading.jpg").is_err());
    assert!(validate_key("../escape/photo.jpg").is_err());
    assert!(validate_key("a/../b.jpg").is_err());
    assert!(validate_key("./photo.jpg").is_err());
    assert!(validate_key("bad\nkey.jpg").is_err());
}

#[test]
fn single_put_uploads_with_checksum_metadata_and_no_clobber() {
    let server = MockServer::start(|req, _| {
        assert_eq!(req.method, "PUT");
        assert!(req.target.starts_with("/photos/out/a.jpg?"));
        assert!(req.target.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert_eq!(
            req.headers.get("if-none-match").map(String::as_str),
            Some("*")
        );
        assert_eq!(
            req.headers.get("content-type").map(String::as_str),
            Some("image/jpeg")
        );
        assert_eq!(
            req.headers.get(META_JOB_TOKEN).map(String::as_str),
            Some("job-digest-1")
        );
        MockReply::Http {
            status: 200,
            headers: vec![("ETag".into(), "\"etag-single-1\"".into())],
            body: Vec::new(),
        }
    });

    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let payload = b"jpeg-bytes-here";
    let receipt = client
        .upload_bytes(
            "out/a.jpg",
            payload,
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-digest-1",
            Cancel::NEVER,
        )
        .unwrap();
    assert!(!receipt.multipart);
    assert!(!receipt.resolved_via_head);
    assert_eq!(receipt.etag, "\"etag-single-1\"");
    assert_eq!(receipt.bytes, payload.len() as u64);
    let expected = SingleChecksum::of_bytes(payload);
    assert_eq!(
        receipt.checksum,
        UploadChecksum::SingleSha256 {
            base64: expected.base64(),
            hex: expected.hex(),
        }
    );
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0]
            .headers
            .get("x-amz-checksum-sha256")
            .map(String::as_str),
        Some(expected.base64().as_str())
    );
    assert_eq!(
        reqs[0].headers.get(META_SINGLE_SHA256).map(String::as_str),
        Some(expected.hex().as_str())
    );
}

#[test]
fn no_clobber_refused_at_configuration_when_provider_lacks_if_none_match() {
    let profile = test_profile("http://127.0.0.1:9000", false);
    assert!(matches!(
        profile.validate_no_clobber_support(),
        Err(S3Error::UnsupportedCapability(_))
    ));
    let client = S3Client::new(profile, small_transfer(1024, 512)).unwrap();
    assert!(matches!(
        client.validate_write_policy(WritePolicy::NoClobber),
        Err(S3Error::UnsupportedCapability(_))
    ));
    assert!(client.validate_write_policy(WritePolicy::Overwrite).is_ok());
    // Refused before any network request is attempted.
    let err = client
        .upload_bytes(
            "out/a.jpg",
            b"abc",
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-1",
            Cancel::NEVER,
        )
        .unwrap_err();
    assert!(matches!(err, S3Error::UnsupportedCapability(_)), "{err}");
}

#[test]
fn single_put_precondition_failed_returns_error() {
    let server = MockServer::start(|_, _| MockReply::Http {
        status: 412,
        headers: Vec::new(),
        body: b"<Error><Code>PreconditionFailed</Code><Message>Already exists</Message></Error>"
            .to_vec(),
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let err = client
        .upload_bytes(
            "out/existing.jpg",
            b"abc",
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-2",
            Cancel::NEVER,
        )
        .unwrap_err();
    assert_eq!(
        err,
        S3Error::PreconditionFailed {
            key: "out/existing.jpg".into()
        }
    );
}

#[test]
fn multipart_upload_uses_composite_part_checksum_never_whole_file_sha256() {
    let payload: Vec<u8> = (0..1100u32).map(|i| (i % 251) as u8).collect();
    let part_size = 400usize;
    let part_checksums: Vec<PartChecksum> = payload
        .chunks(part_size)
        .map(PartChecksum::of_bytes)
        .collect();
    let composite = MultipartCompositeChecksum::from_parts(&part_checksums)
        .unwrap()
        .formatted();
    let whole_file = SingleChecksum::of_bytes(&payload).base64();
    assert_ne!(composite, whole_file);

    let composite_for_server = composite.clone();
    let server = MockServer::start(move |req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            assert_eq!(
                req.headers.get(META_COMPOSITE_SHA256).map(String::as_str),
                Some(composite_for_server.as_str())
            );
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-42</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" && req.target.contains("uploadId=up-42") {
            let part_no = if req.target.contains("partNumber=1") {
                1
            } else if req.target.contains("partNumber=2") {
                2
            } else {
                3
            };
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), format!("\"part-etag-{part_no}\""))],
                body: Vec::new(),
            }
        } else if req.method == "POST" && req.target.contains("uploadId=up-42") {
            assert_eq!(
                req.headers.get("if-none-match").map(String::as_str),
                Some("*")
            );
            assert_eq!(
                req.headers.get("x-amz-checksum-sha256").map(String::as_str),
                Some(composite_for_server.as_str())
            );
            let xml = String::from_utf8_lossy(&req.body);
            assert!(xml.contains("<PartNumber>1</PartNumber>"), "{xml}");
            assert!(xml.contains("<PartNumber>2</PartNumber>"), "{xml}");
            assert!(xml.contains("<PartNumber>3</PartNumber>"), "{xml}");
            assert!(xml.contains("<ChecksumSHA256>"), "{xml}");
            let body = format!(
                "<CompleteMultipartUploadResult><ETag>\"mp-etag-3\"</ETag><ChecksumSHA256>{composite_for_server}</ChecksumSHA256></CompleteMultipartUploadResult>"
            );
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: body.into_bytes(),
            }
        } else {
            panic!("unexpected request: {req:?}");
        }
    });

    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(500, 400),
    )
    .unwrap();
    let receipt = client
        .upload_bytes(
            "out/large.tif",
            &payload,
            "image/tiff",
            WritePolicy::NoClobber,
            "job-mp-1",
            Cancel::NEVER,
        )
        .unwrap();
    assert!(receipt.multipart);
    assert!(!receipt.resolved_via_head);
    assert_eq!(receipt.etag, "\"mp-etag-3\"");
    assert_eq!(
        receipt.checksum,
        UploadChecksum::MultipartCompositeSha256 {
            composite,
            part_count: 3,
        }
    );
    assert_eq!(server.requests().len(), 5); // Create + 3 Parts + Complete
}

#[test]
fn complete_multipart_http_200_xml_error_is_detected_and_aborted() {
    let server = MockServer::start(|req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-200-err</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" {
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"p1\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "POST" && req.target.contains("uploadId=up-200-err") {
            // S3 streams whitespace then an <Error> inside HTTP 200 OK.
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"   \n<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>InternalError</Code><Message>We encountered an internal error.</Message><RequestId>req-99</RequestId></Error>".to_vec(),
            }
        } else if req.method == "DELETE" && req.target.contains("uploadId=up-200-err") {
            MockReply::Http {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            panic!("unexpected request: {req:?}");
        }
    });

    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(100, 100),
    )
    .unwrap();
    let payload = vec![7u8; 250];
    let err = client
        .upload_bytes(
            "out/fail200.tif",
            &payload,
            "image/tiff",
            WritePolicy::Overwrite,
            "job-200-err",
            Cancel::NEVER,
        )
        .unwrap_err();
    match err {
        S3Error::Service { status, error } => {
            assert_eq!(status, 200);
            assert_eq!(error.code, "InternalError");
            assert_eq!(error.request_id.as_deref(), Some("req-99"));
        }
        other => panic!("expected Service 200 error, got {other:?}"),
    }
    let reqs = server.requests();
    assert!(
        reqs.iter()
            .any(|r| r.method == "DELETE" && r.target.contains("uploadId=up-200-err")),
        "expected AbortMultipartUpload after 200 XML Error: {reqs:?}"
    );
}

#[test]
fn multipart_failure_and_cancellation_both_send_abort() {
    // 1. Mid-upload part 2 server failure -> AbortMultipartUpload sent.
    let server = MockServer::start(|req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-fail-p2</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" && req.target.contains("partNumber=1") {
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"p1\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "PUT" && req.target.contains("partNumber=2") {
            MockReply::Http {
                status: 500,
                headers: Vec::new(),
                body: b"<Error><Code>InternalError</Code><Message>disk full</Message></Error>"
                    .to_vec(),
            }
        } else if req.method == "DELETE" && req.target.contains("uploadId=up-fail-p2") {
            MockReply::Http {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            panic!("unexpected request: {req:?}");
        }
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(100, 100),
    )
    .unwrap();
    let err = client
        .upload_bytes(
            "out/p2fail.tif",
            &vec![1u8; 300],
            "image/tiff",
            WritePolicy::Overwrite,
            "job-p2",
            Cancel::NEVER,
        )
        .unwrap_err();
    assert!(matches!(err, S3Error::Service { status: 500, .. }));
    assert!(
        server
            .requests()
            .iter()
            .any(|r| r.method == "DELETE" && r.target.contains("uploadId=up-fail-p2"))
    );

    // 2. Cancellation triggered after part 1 -> AbortMultipartUpload sent.
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_in_server = Arc::clone(&cancel);
    let server2 = MockServer::start(move |req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-cancel</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" && req.target.contains("partNumber=1") {
            cancel_in_server.store(true, Ordering::Relaxed);
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"p1\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "DELETE" && req.target.contains("uploadId=up-cancel") {
            MockReply::Http {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            panic!("unexpected request after cancel: {req:?}");
        }
    });
    let client2 = S3Client::new(
        test_profile(&server2.endpoint, true),
        small_transfer(100, 100),
    )
    .unwrap();
    let err2 = client2
        .upload_bytes(
            "out/cancelled.tif",
            &vec![2u8; 300],
            "image/tiff",
            WritePolicy::Overwrite,
            "job-cancel",
            Cancel::new(&cancel),
        )
        .unwrap_err();
    assert_eq!(err2, S3Error::Cancelled);
    assert!(
        server2
            .requests()
            .iter()
            .any(|r| r.method == "DELETE" && r.target.contains("uploadId=up-cancel"))
    );
}

#[test]
fn lost_response_is_resolved_via_head_for_single_put_and_multipart() {
    // 1. Single PUT dropped after commit -> HEAD confirms our job token + size + sha256.
    let payload = b"resolved-via-head-payload";
    let sha_hex = SingleChecksum::of_bytes(payload).hex();
    let server = MockServer::start(move |req, _| {
        if req.method == "PUT" {
            MockReply::DropConnection
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 200,
                headers: vec![
                    ("ETag".into(), "\"etag-head-1\"".into()),
                    ("Content-Length".into(), payload.len().to_string()),
                    (META_JOB_TOKEN.into(), "job-lost-1".into()),
                    (META_SINGLE_SHA256.into(), sha_hex.clone()),
                ],
                body: Vec::new(),
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let receipt = client
        .upload_bytes(
            "out/lost.jpg",
            payload,
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-lost-1",
            Cancel::NEVER,
        )
        .unwrap();
    assert!(receipt.resolved_via_head);
    assert_eq!(receipt.etag, "\"etag-head-1\"");

    // 2. Single PUT dropped after its whole body was sent, and HEAD finds
    // nothing yet -> ambiguous: S3 may still be committing it.
    let server_missing = MockServer::start(|req, _| {
        if req.method == "PUT" {
            MockReply::DropConnection
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });
    let client_missing = S3Client::new(
        test_profile(&server_missing.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let err = client_missing
        .upload_bytes(
            "out/lost404.jpg",
            payload,
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-lost-404",
            Cancel::NEVER,
        )
        .unwrap_err();
    assert!(matches!(err, S3Error::AmbiguousWrite { .. }), "{err}");

    // 3. Single PUT dropped under NoClobber, HEAD shows another writer's object -> PreconditionFailed.
    let server_other = MockServer::start(|req, _| {
        if req.method == "PUT" {
            MockReply::DropConnection
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 200,
                headers: vec![
                    ("ETag".into(), "\"other-writer\"".into()),
                    ("Content-Length".into(), "999".into()),
                    (META_JOB_TOKEN.into(), "someone-else".into()),
                ],
                body: Vec::new(),
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });
    let client_other = S3Client::new(
        test_profile(&server_other.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let err = client_other
        .upload_bytes(
            "out/race.jpg",
            payload,
            "image/jpeg",
            WritePolicy::NoClobber,
            "job-race",
            Cancel::NEVER,
        )
        .unwrap_err();
    assert!(matches!(err, S3Error::PreconditionFailed { .. }), "{err}");

    // 4. Multipart CompleteMultipartUpload response lost after commit -> HEAD confirms composite checksum.
    let mp_payload = vec![42u8; 300];
    let parts: Vec<PartChecksum> = mp_payload.chunks(120).map(PartChecksum::of_bytes).collect();
    let composite = MultipartCompositeChecksum::from_parts(&parts)
        .unwrap()
        .formatted();
    let server_mp = MockServer::start(move |req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-lost</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" {
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"part\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "POST" && req.target.contains("uploadId=up-lost") {
            MockReply::DropConnection
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 200,
                headers: vec![
                    ("ETag".into(), "\"mp-head-etag\"".into()),
                    ("Content-Length".into(), mp_payload.len().to_string()),
                    (META_JOB_TOKEN.into(), "job-mp-lost".into()),
                    (META_COMPOSITE_SHA256.into(), composite.clone()),
                ],
                body: Vec::new(),
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });
    let client_mp = S3Client::new(
        test_profile(&server_mp.endpoint, true),
        small_transfer(120, 120),
    )
    .unwrap();
    let receipt_mp = client_mp
        .upload_bytes(
            "out/mp-lost.tif",
            &vec![42u8; 300],
            "image/tiff",
            WritePolicy::NoClobber,
            "job-mp-lost",
            Cancel::NEVER,
        )
        .unwrap();
    assert!(receipt_mp.multipart);
    assert!(receipt_mp.resolved_via_head);
    assert_eq!(receipt_mp.etag, "\"mp-head-etag\"");
}

#[test]
fn s3_source_read_uses_if_match_and_fails_deterministically_when_stale() {
    let current_etag = Arc::new(Mutex::new("\"etag-v1\"".to_string()));
    let etag_for_server = Arc::clone(&current_etag);
    let server = MockServer::start(move |req, _| {
        let active = etag_for_server.lock().unwrap().clone();
        if req.method == "HEAD" {
            MockReply::Http {
                status: 200,
                headers: vec![
                    ("ETag".into(), active),
                    ("Content-Length".into(), "11".into()),
                ],
                body: Vec::new(),
            }
        } else if req.method == "GET" {
            let want = req.headers.get("if-match").cloned().unwrap_or_default();
            if want != active {
                MockReply::Http {
                    status: 412,
                    headers: vec![("ETag".into(), active)],
                    body: b"<Error><Code>PreconditionFailed</Code><Message>ETag mismatch</Message></Error>".to_vec(),
                }
            } else {
                MockReply::Http {
                    status: 200,
                    headers: vec![("ETag".into(), active)],
                    body: b"raw-bytes-1".to_vec(),
                }
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });

    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    // Capture source ETag via HEAD.
    let meta = client.head_object("in/photo.dng", Cancel::NEVER).unwrap();
    assert_eq!(meta.etag, "\"etag-v1\"");

    // Matching If-Match succeeds.
    let mut out = Vec::new();
    let downloaded = client
        .get_object_if_match("in/photo.dng", &meta.etag, &mut out, 1024, Cancel::NEVER)
        .unwrap();
    assert_eq!(out, b"raw-bytes-1");
    assert_eq!(downloaded.etag, "\"etag-v1\"");

    // Object is replaced mid-job -> If-Match fails deterministically as StaleSource.
    *current_etag.lock().unwrap() = "\"etag-v2\"".into();
    let mut stale_out = Vec::new();
    let err = client
        .get_object_if_match(
            "in/photo.dng",
            &meta.etag,
            &mut stale_out,
            1024,
            Cancel::NEVER,
        )
        .unwrap_err();
    assert_eq!(
        err,
        S3Error::StaleSource {
            key: "in/photo.dng".into(),
            expected_etag: "\"etag-v1\"".into(),
            actual_etag: Some("\"etag-v2\"".into()),
        }
    );
    assert!(stale_out.is_empty());
}

/// A multipart upload whose completion answers `body` with HTTP 200, and
/// whose object `HEAD` answers 404. Returns the upload's outcome and the
/// methods the server saw.
fn complete_answering(body: &'static str) -> (Result<UploadReceipt, S3Error>, Vec<String>) {
    complete_with(
        MockReply::Http {
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        },
        None,
    )
}

/// As [`complete_answering`], with the completion answered `reply`, and
/// `cancel` set as the completion arrives when given.
fn complete_with(
    reply: MockReply,
    cancel: Option<Arc<AtomicBool>>,
) -> (Result<UploadReceipt, S3Error>, Vec<String>) {
    let reply = Mutex::new(Some(reply));
    let cancel_server = cancel.clone();
    let server = MockServer::start(move |req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-7</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" {
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"part\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "POST" {
            if let Some(flag) = &cancel_server {
                flag.store(true, Ordering::SeqCst);
            }
            reply.lock().unwrap().take().expect("one completion")
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            MockReply::Http {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        }
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(120, 120),
    )
    .unwrap();
    let flag = cancel.unwrap_or_default();
    let outcome = client.upload_bytes(
        "out/unclear.tif",
        &[7u8; 300],
        "image/tiff",
        WritePolicy::NoClobber,
        "job-unclear",
        Cancel::new(&flag),
    );
    let methods = server.requests().into_iter().map(|r| r.method).collect();
    (outcome, methods)
}

#[test]
fn an_unclear_completion_is_ambiguous_and_never_aborted() {
    // A 200 whose body is not XML: S3 sends the status before it knows the
    // outcome, so the object is looked up, and not finding it yet is not
    // proof the completion failed.
    let (outcome, methods) = complete_answering("   ");
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    assert!(methods.iter().any(|m| m == "HEAD"), "{methods:?}");
    assert!(!methods.iter().any(|m| m == "DELETE"), "{methods:?}");
    // Published with another checksum: neither done nor never written.
    let (outcome, methods) = complete_answering(
        "<CompleteMultipartUploadResult><ETag>\"e\"</ETag><ChecksumSHA256>AAAA-3</ChecksumSHA256></CompleteMultipartUploadResult>",
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    assert!(!methods.iter().any(|m| m == "DELETE"), "{methods:?}");
}

#[test]
fn an_unclear_overwrite_completion_finding_older_object_is_never_aborted() {
    // Under Overwrite, S3 still serves the previous object while
    // CompleteMultipartUpload is assembling; finding a non-matching object on
    // HEAD must report AmbiguousWrite without sending AbortMultipartUpload.
    let server = MockServer::start(|req, _| {
        if req.method == "POST" && req.target.contains("uploads=1") {
            MockReply::Http {
                status: 200,
                headers: Vec::new(),
                body: b"<InitiateMultipartUploadResult><UploadId>up-ow</UploadId></InitiateMultipartUploadResult>".to_vec(),
            }
        } else if req.method == "PUT" {
            MockReply::Http {
                status: 200,
                headers: vec![("ETag".into(), "\"p\"".into())],
                body: Vec::new(),
            }
        } else if req.method == "POST" {
            MockReply::DropConnection
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 200,
                headers: vec![
                    ("ETag".into(), "\"older-object\"".into()),
                    ("Content-Length".into(), "12".into()),
                    ("x-amz-meta-rawmakase-job-token".into(), "older-job".into()),
                ],
                body: Vec::new(),
            }
        } else {
            MockReply::Http {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        }
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(120, 120),
    )
    .unwrap();
    let outcome = client.upload_bytes(
        "exports/overwrite.bin",
        &[9u8; 300],
        "application/octet-stream",
        WritePolicy::Overwrite,
        "new-job-token",
        Cancel::NEVER,
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    let methods: Vec<String> = server.requests().into_iter().map(|r| r.method).collect();
    assert!(methods.iter().any(|m| m == "HEAD"), "{methods:?}");
    assert!(
        !methods.iter().any(|m| m == "DELETE"),
        "overwrite must not abort an in-flight completion: {methods:?}"
    );
}

#[test]
fn a_composite_checksum_without_the_part_count_is_accepted() {
    let parts: Vec<PartChecksum> = [7u8; 300].chunks(120).map(PartChecksum::of_bytes).collect();
    let composite = MultipartCompositeChecksum::from_parts(&parts)
        .unwrap()
        .formatted();
    let b64 = composite.split_once('-').unwrap().0.to_string();
    let body: &'static str = Box::leak(
        format!("<CompleteMultipartUploadResult><ETag>\"e\"</ETag><ChecksumSHA256>{b64}</ChecksumSHA256></CompleteMultipartUploadResult>")
            .into_boxed_str(),
    );
    let (outcome, _) = complete_answering(body);
    assert_eq!(outcome.unwrap().etag, "\"e\"");
}

#[test]
fn a_server_error_or_cancel_after_completion_was_sent_is_ambiguous() {
    // S3 asks clients to retry a 5xx; it doesn't prove the object is absent.
    let (outcome, methods) = complete_with(
        MockReply::Http {
            status: 503,
            headers: Vec::new(),
            body: b"<Error><Code>SlowDown</Code></Error>".to_vec(),
        },
        None,
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    assert!(methods.iter().any(|m| m == "HEAD"), "{methods:?}");
    assert!(!methods.iter().any(|m| m == "DELETE"), "{methods:?}");
    // Cancelled while S3 assembles the object, then the answer is lost.
    let (outcome, methods) = complete_with(
        MockReply::DropConnection,
        Some(Arc::new(AtomicBool::new(false))),
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    assert!(!methods.iter().any(|m| m == "DELETE"), "{methods:?}");
}

/// A single PUT answered `reply`, with `HEAD` answering 404; `cancel` is set
/// as the PUT arrives when given.
fn single_put_with(
    reply: MockReply,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<UploadReceipt, S3Error> {
    let reply = Mutex::new(Some(reply));
    let cancel_server = cancel.clone();
    let server = MockServer::start(move |req, _| {
        if req.method == "PUT" {
            if let Some(flag) = &cancel_server {
                flag.store(true, Ordering::SeqCst);
            }
            reply.lock().unwrap().take().expect("one PUT")
        } else if req.method == "HEAD" {
            MockReply::Http {
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            }
        } else {
            panic!("unexpected {req:?}");
        }
    });
    let client = S3Client::new(
        test_profile(&server.endpoint, true),
        small_transfer(1024, 512),
    )
    .unwrap();
    let flag = cancel.unwrap_or_default();
    client.upload_bytes(
        "out/single.jpg",
        b"single-put-payload",
        "image/jpeg",
        WritePolicy::NoClobber,
        "job-single",
        Cancel::new(&flag),
    )
}

#[test]
fn a_single_put_server_error_or_cancel_after_its_body_is_ambiguous() {
    let outcome = single_put_with(
        MockReply::Http {
            status: 503,
            headers: Vec::new(),
            body: b"<Error><Code>SlowDown</Code></Error>".to_vec(),
        },
        None,
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    let outcome = single_put_with(
        MockReply::DropConnection,
        Some(Arc::new(AtomicBool::new(false))),
    );
    assert!(
        matches!(outcome, Err(S3Error::AmbiguousWrite { .. })),
        "{outcome:?}"
    );
    // A 4xx is S3 refusing the write: a definite failure.
    let outcome = single_put_with(
        MockReply::Http {
            status: 403,
            headers: Vec::new(),
            body: b"<Error><Code>AccessDenied</Code></Error>".to_vec(),
        },
        None,
    );
    assert!(
        matches!(outcome, Err(S3Error::Service { status: 403, .. })),
        "{outcome:?}"
    );
}

/// An endpoint that redirects (`http://` to `https://`, a login page on a
/// public network) never stored the object: the redirect is not followed,
/// which would turn the PUT into a GET without its body and count the page's
/// 200 as published, and the presigned URL goes nowhere else.
#[test]
fn a_redirect_is_a_failure_and_is_not_followed() {
    let elsewhere = MockServer::start(|_, _| MockReply::Http {
        status: 200,
        headers: vec![("ETag".into(), "\"a-page\"".into())],
        body: b"<html>Sign in</html>".to_vec(),
    });
    let location = format!("{}/login", elsewhere.endpoint);
    for status in [301, 302, 303, 307, 308] {
        let location = location.clone();
        let server = MockServer::start(move |_, _| MockReply::Http {
            status,
            headers: vec![("Location".into(), location.clone())],
            body: Vec::new(),
        });
        let client =
            S3Client::new(test_profile(&server.endpoint, true), small_transfer(64, 64)).unwrap();
        for (bytes, policy) in [
            (&[1u8; 10][..], WritePolicy::NoClobber),
            (&[1u8; 10][..], WritePolicy::Overwrite),
            (&[2u8; 200][..], WritePolicy::Overwrite),
        ] {
            let sent = client.upload_bytes(
                "out/a.jpg",
                bytes,
                "image/jpeg",
                policy,
                "job-redirect",
                Cancel::NEVER,
            );
            assert!(
                matches!(sent, Err(S3Error::Service { status: s, .. }) if s == status),
                "{status}: {sent:?}"
            );
        }
        let head = client.head_object("out/a.jpg", Cancel::NEVER);
        assert!(
            matches!(head, Err(S3Error::Service { status: s, .. }) if s == status),
            "{status}: {head:?}"
        );
    }
    assert_eq!(elsewhere.requests().len(), 0);
}
