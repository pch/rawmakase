//! Where an export's files go: the bucket the extension's settings name, and
//! the folder in it that the export chose.
use rawmakase_extension::protocol::method::ExportBegin;
use rawmakase_extension::{ErrorCode, RemoteError};
use rawmakase_s3::{Capabilities, Credentials, Profile, S3Client, TransferConfig, WritePolicy};
use serde_json::{Map, Value};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

/// Where the user sets what is missing.
const SETTINGS: &str = "Preferences > Extensions > S3 Upload";

/// The targets a user can set up: what their settings' and destinations' ids
/// end in (`endpoint`, `endpoint-2`).
pub(crate) const SLOTS: [&str; 4] = ["", "-2", "-3", "-4"];

/// Where one export's files go, read once when the export begins, so a
/// setting changed meanwhile doesn't split it over two buckets.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    /// The client of the bucket.
    pub(crate) client: S3Client,
    /// The folder in the bucket, without a slash at either end.
    pub(crate) folder: String,
    /// Whether files already there are replaced.
    pub(crate) policy: WritePolicy,
    /// Whether the exported files are deleted once they are sent.
    pub(crate) delete_local: bool,
}

impl Target {
    /// The target of the export `begin` starts, with the extension's
    /// `settings` of the target `slot`; or why it can't be sent.
    pub(crate) fn new(
        settings: &Map<String, Value>,
        slot: &str,
        begin: &ExportBegin,
    ) -> Result<Self, RemoteError> {
        let client = S3Client::new(profile(settings, slot)?, TransferConfig::default())
            .map_err(|e| setup(e.to_string()))?;
        Ok(Self {
            client,
            folder: folder(
                begin.option_str("folder").unwrap_or_default(),
                begin.folder.as_deref(),
            )?,
            policy: match begin.option_bool("overwrite") {
                Some(true) => WritePolicy::Overwrite,
                _ => WritePolicy::NoClobber,
            },
            delete_local: begin.option_bool("delete-local") == Some(true),
        })
    }

    /// The object key of the file `name`. Composed (NFC), as the folder is:
    /// macOS may hand over a name with its accents apart, which the bucket
    /// would keep as another one than the same name typed elsewhere.
    pub(crate) fn key(&self, name: &str) -> String {
        format!("{}/{}", self.folder, name.nfc().collect::<String>())
    }

    /// The folder as the user sees it, with its bucket.
    pub(crate) fn shown(&self) -> String {
        format!("{}/{}", self.client.profile().bucket, self.folder)
    }
}

/// The user has something to set up first.
fn setup(why: impl Into<String>) -> RemoteError {
    RemoteError::new(ErrorCode::NeedsSetup, why)
}

/// The storage the `settings` of target `slot` describe, or what they lack.
fn profile(settings: &Map<String, Value>, slot: &str) -> Result<Profile, RemoteError> {
    let get = |id: &str| settings.get(&format!("{id}{slot}"));
    let text = |id: &str| {
        get(id)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let name = match text("name") {
        name if name.is_empty() => "this target".into(),
        name => name,
    };
    let (endpoint, bucket) = (text("endpoint"), text("bucket"));
    let (access_key_id, secret_access_key) = (text("access-key"), text("secret-key"));
    let missing: Vec<&str> = [
        (&endpoint, "the endpoint"),
        (&bucket, "the bucket"),
        (&access_key_id, "the access key ID"),
        (&secret_access_key, "the secret access key"),
    ]
    .into_iter()
    .filter_map(|(value, name)| value.is_empty().then_some(name))
    .collect();
    if let Some((last, rest)) = missing.split_last() {
        let list = match rest {
            [] => last.to_string(),
            rest => format!("{} and {last}", rest.join(", ")),
        };
        return Err(setup(format!("set {list} of {name} in {SETTINGS}")));
    }
    if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
        return Err(setup(format!(
            "the endpoint of {name} in {SETTINGS} must start with https:// (or http:// for a server on your network)"
        )));
    }
    let region = match text("region") {
        region if region.is_empty() => "auto".into(),
        region => region,
    };
    Ok(Profile {
        name: "S3 Upload".into(),
        endpoint,
        bucket,
        region,
        path_style: get("path-style").and_then(Value::as_bool).unwrap_or(true),
        capabilities: Capabilities::default(),
        credentials: Credentials {
            access_key_id,
            secret_access_key,
            session_token: None,
        },
    })
}

/// The folder in the bucket: the one `chosen` for the export, else the name
/// of the folder it writes to.
fn folder(chosen: &str, export: Option<&Path>) -> Result<String, RemoteError> {
    let invalid = |why: &str| RemoteError::new(ErrorCode::InvalidRequest, why);
    let name = match chosen.trim() {
        "" => export
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| {
                invalid(
                    "enter a Bucket folder under Send To: this export has no one folder to name it after",
                )
            })?,
        chosen => chosen.to_string(),
    };
    let parts: Vec<String> = name
        .split('/')
        .map(|part| part.trim().nfc().collect::<String>())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() || parts.iter().any(|p| p == "." || p == "..") {
        return Err(invalid(
            "the Bucket folder under Send To isn't a folder's name",
        ));
    }
    if parts.iter().any(|p| p.chars().any(char::is_control)) {
        return Err(invalid(
            "the Bucket folder under Send To has characters a name can't have",
        ));
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_one_chosen_or_the_exports() {
        let export = Some(Path::new("/Users/jane/Pictures/Wedding"));
        assert_eq!(folder("", export).unwrap(), "Wedding");
        assert_eq!(folder("  ", export).unwrap(), "Wedding");
        assert_eq!(folder(" Ola & Tomek ", export).unwrap(), "Ola & Tomek");
        assert_eq!(folder("/2026//Wedding/", None).unwrap(), "2026/Wedding");
        // An accent typed apart and composed name the same folder.
        assert_eq!(folder("Zu\u{308}rich", None).unwrap(), "Z\u{fc}rich");
        for (chosen, export) in [
            ("", None),
            ("", Some(Path::new("/"))),
            ("/", export),
            ("../other", export),
            ("a/./b", export),
            ("a\tb", export),
        ] {
            let error = folder(chosen, export).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidRequest, "{chosen:?}");
        }
    }
}
