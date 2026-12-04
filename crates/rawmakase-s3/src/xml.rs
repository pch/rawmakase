//! S3 XML serialization and parsing over `roxmltree`.
//!
//! `CompleteMultipartUpload` responses are always parsed even on HTTP 200
//! because S3 may stream whitespace keep-alives followed by an `<Error>` body
//! after committing a 200 status line.
use crate::S3Error;

/// A completed part entry sent in the `CompleteMultipartUpload` XML body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompletedPart {
    pub(crate) part_number: u16,
    pub(crate) etag: String,
    pub(crate) checksum_sha256: String,
}

/// An S3 `<Error>` XML payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceError {
    /// S3 error code (`<Code>`), e.g. `InternalError`, `PreconditionFailed`.
    pub code: String,
    /// Human-readable error message (`<Message>`).
    pub message: String,
    /// Optional request identifier (`<RequestId>`).
    pub request_id: Option<String>,
}

/// Parsed outcome of a `CompleteMultipartUpload` HTTP 200 response body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CompleteResponse {
    /// Normal `<CompleteMultipartUploadResult>` payload.
    Completed {
        etag: String,
        checksum_sha256: Option<String>,
    },
    /// Embedded `<Error>` payload delivered inside an HTTP 200 response.
    Error(ServiceError),
}

/// Builds the `<CompleteMultipartUpload>` XML body including each part's ETag
/// and SHA-256 checksum.
pub(crate) fn build_complete_multipart_body(parts: &[CompletedPart]) -> String {
    let mut xml = String::from("<CompleteMultipartUpload>");
    for part in parts {
        xml.push_str("<Part><PartNumber>");
        xml.push_str(&part.part_number.to_string());
        xml.push_str("</PartNumber><ETag>");
        push_xml_escaped(&mut xml, &part.etag);
        xml.push_str("</ETag><ChecksumSHA256>");
        push_xml_escaped(&mut xml, &part.checksum_sha256);
        xml.push_str("</ChecksumSHA256></Part>");
    }
    xml.push_str("</CompleteMultipartUpload>");
    xml
}

fn push_xml_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

/// Parses the XML response of `CreateMultipartUpload` and returns its
/// `<UploadId>`.
pub(crate) fn parse_create_multipart(body: &str) -> Result<String, S3Error> {
    let doc = roxmltree::Document::parse(body.trim())
        .map_err(|e| S3Error::InvalidResponse(format!("invalid CreateMultipartUpload XML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() == "Error" {
        return Err(S3Error::Service {
            status: 200,
            error: extract_error(root),
        });
    }
    if root.tag_name().name() != "InitiateMultipartUploadResult" {
        return Err(S3Error::InvalidResponse(format!(
            "unexpected CreateMultipartUpload root element <{}>",
            root.tag_name().name()
        )));
    }
    let upload_id = child_text(root, "UploadId")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            S3Error::InvalidResponse("CreateMultipartUpload response missing <UploadId>".into())
        })?;
    Ok(upload_id)
}

/// Parses the XML response of `CompleteMultipartUpload`, distinguishing
/// `<CompleteMultipartUploadResult>` from an `<Error>` inside HTTP 200.
pub(crate) fn parse_complete_multipart(body: &str) -> Result<CompleteResponse, S3Error> {
    let doc = roxmltree::Document::parse(body.trim()).map_err(|e| {
        S3Error::InvalidResponse(format!("invalid CompleteMultipartUpload XML: {e}"))
    })?;
    let root = doc.root_element();
    match root.tag_name().name() {
        "Error" => Ok(CompleteResponse::Error(extract_error(root))),
        "CompleteMultipartUploadResult" => {
            let etag = child_text(root, "ETag")
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    S3Error::InvalidResponse("CompleteMultipartUploadResult missing <ETag>".into())
                })?;
            let checksum_sha256 = child_text(root, "ChecksumSHA256").filter(|s| !s.is_empty());
            Ok(CompleteResponse::Completed {
                etag,
                checksum_sha256,
            })
        }
        other => Err(S3Error::InvalidResponse(format!(
            "unexpected CompleteMultipartUpload root element <{other}>"
        ))),
    }
}

/// Parses an S3 XML `<Error>` payload from a non-2xx response body when
/// present; falls back to the HTTP status and raw body snippet.
pub(crate) fn parse_error_body(status: u16, body: &str) -> ServiceError {
    if let Ok(doc) = roxmltree::Document::parse(body.trim()) {
        let root = doc.root_element();
        if root.tag_name().name() == "Error" {
            return extract_error(root);
        }
    }
    let snippet: String = body.trim().chars().take(256).collect();
    ServiceError {
        code: format!("Http{status}"),
        message: if snippet.is_empty() {
            format!("HTTP status {status}")
        } else {
            snippet
        },
        request_id: None,
    }
}

fn extract_error(root: roxmltree::Node<'_, '_>) -> ServiceError {
    ServiceError {
        code: child_text(root, "Code").unwrap_or_else(|| "UnknownError".into()),
        message: child_text(root, "Message").unwrap_or_default(),
        request_id: child_text(root, "RequestId").filter(|s| !s.is_empty()),
    }
}

fn child_text(parent: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    parent
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .and_then(|n| n.text())
        .map(|t| t.trim().to_string())
}
