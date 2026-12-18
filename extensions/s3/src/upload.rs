//! One file's upload: whether it is there already, the attempts, and what to
//! tell the user when it fails.
use crate::target::Target;
use rawmakase_cancel::Cancel;
use rawmakase_extension::protocol::method::{ExportFile, Sent};
use rawmakase_s3::{S3Error, WritePolicy};
use std::time::Duration;

/// How long to wait before each further attempt after one that may pass: a
/// dropped connection, a server too busy.
pub(crate) const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

/// How a file's upload went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// It is in the bucket.
    Sent,
    /// It isn't: whether on purpose, and why.
    Not(Sent, String),
    /// Nothing can be sent with these settings (a wrong key, no such
    /// bucket), so the files after it needn't be tried.
    Refused(String),
    /// The server couldn't be reached, in any attempt.
    Unreachable(String),
    /// The delivery was stopped.
    Cancelled,
}

/// Uploads `file` to `key`. `token` marks the object as this upload's, so the
/// client recognises one whose answer was lost. `pause` waits before another
/// attempt, and says whether to make it.
pub(crate) fn upload(
    target: &Target,
    key: &str,
    file: &ExportFile,
    token: &str,
    cancel: Cancel<'_>,
    pause: impl Fn(Duration) -> bool,
) -> Outcome {
    let client = &target.client;
    // Asked first as well as with the write: a large file isn't sent only to
    // be refused at its end, and storage that ignores `If-None-Match` still
    // doesn't replace what is there.
    if target.policy == WritePolicy::NoClobber {
        match attempts(cancel, &pause, || client.head_object(key, cancel)) {
            Err(S3Error::NotFound { .. }) => {}
            Err(_) if cancel.is_cancelled() => return Outcome::Cancelled,
            // It may be there: not written while nobody can say.
            Err(e) if may_pass(&e) => return failed(&e),
            // The server won't say (403 for a key that may only write), or
            // the settings are wrong, which the write's answer explains.
            Err(S3Error::Service {
                status: 300..=499, ..
            }) => {}
            // An answer about an object, if an incomplete one.
            Ok(_) | Err(S3Error::InvalidResponse(_)) => return exists(),
            Err(e) => return failed(&e),
        }
    }
    let content_type = content_type(&file.name);
    let mut unsure = false;
    let sent = attempts(cancel, &pause, || {
        let sent = client.upload_file(key, &file.path, content_type, target.policy, token, cancel);
        unsure |= matches!(sent, Err(S3Error::AmbiguousWrite { .. }));
        sent
    });
    match sent {
        Ok(_) => Outcome::Sent,
        Err(_) if cancel.is_cancelled() => Outcome::Cancelled,
        // What is there now may be what an attempt without a clear answer
        // left, whole or not: neither sent nor somebody else's.
        Err(S3Error::PreconditionFailed { .. }) if unsure => unconfirmed(),
        Err(S3Error::PreconditionFailed { .. }) => exists(),
        Err(e) => failed(&e),
    }
}

/// `request`, made again after each of [`RETRIES`] while its error may pass.
fn attempts<T>(
    cancel: Cancel<'_>,
    pause: impl Fn(Duration) -> bool,
    mut request: impl FnMut() -> Result<T, S3Error>,
) -> Result<T, S3Error> {
    let mut waits = RETRIES.iter();
    loop {
        let answer = request();
        match (&answer, waits.next()) {
            (Err(e), Some(wait)) if may_pass(e) && !cancel.is_cancelled() && pause(*wait) => {}
            _ => return answer,
        }
    }
}

/// A file of that name is in the folder already.
fn exists() -> Outcome {
    Outcome::Not(
        Sent::Skipped,
        "already exists in the bucket, not replaced".into(),
    )
}

/// The file may or may not be in the bucket.
fn unconfirmed() -> Outcome {
    Outcome::Not(
        Sent::Failed,
        "the server didn't confirm the upload; look whether it arrived".into(),
    )
}

/// Whether trying again may help.
fn may_pass(error: &S3Error) -> bool {
    match error {
        S3Error::Transport(_) | S3Error::AmbiguousWrite { .. } => true,
        // 409: another write of the same key was under way.
        S3Error::Service { status, error } => match status {
            408 | 409 | 429 | 500.. => true,
            // A multipart upload's end can fail after its 200 was sent.
            200 => matches!(
                error.code.as_str(),
                "InternalError" | "SlowDown" | "ServiceUnavailable" | "RequestTimeout"
            ),
            _ => false,
        },
        _ => false,
    }
}

/// What `error` means for the file, in the user's words.
fn failed(error: &S3Error) -> Outcome {
    let failed = |why: String| Outcome::Not(Sent::Failed, why);
    match error {
        S3Error::Service { status, error } => {
            let said = match error.message.trim() {
                "" => format!("the server answered HTTP {status}"),
                message => message.trim_end_matches('.').to_string(),
            };
            // A redirect without S3's own answer: a login page, or another
            // address for the endpoint.
            if (300..400).contains(status) && error.code == format!("Http{status}") {
                return failed(format!(
                    "the endpoint sends it elsewhere (HTTP {status}); check its address"
                ));
            }
            let why = match error.code.trim() {
                "" => said,
                code => format!("{said} ({code})"),
            };
            match error.code.as_str() {
                "InvalidAccessKeyId"
                | "SignatureDoesNotMatch"
                | "RequestTimeTooSkewed"
                | "AuthorizationHeaderMalformed"
                | "PermanentRedirect"
                | "InvalidBucketName"
                | "NoSuchBucket" => Outcome::Refused(why),
                _ => failed(why),
            }
        }
        S3Error::AmbiguousWrite { .. } => unconfirmed(),
        S3Error::Transport(why) => Outcome::Unreachable(format!("the connection failed: {why}")),
        S3Error::Io(why) => failed(why.clone()),
        other => failed(other.to_string()),
    }
}

/// The content type of an exported file, by its name's extension.
fn content_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("tif" | "tiff") => "image/tiff",
        Some("png") => "image/png",
        Some("jxl") => "image/jxl",
        Some("avif") => "image/avif",
        Some("dng") => "image/x-adobe-dng",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_follow_the_extension_in_any_case() {
        assert_eq!(content_type("a.JPG"), "image/jpeg");
        assert_eq!(content_type("a.b.jxl"), "image/jxl");
        assert_eq!(content_type("jpg"), "application/octet-stream");
    }
}
