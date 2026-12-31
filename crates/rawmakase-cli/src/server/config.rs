//! The server's configuration file (`--config`, TOML) and its command-line
//! overrides.
//!
//! Everything a job may touch is the administrator's choice here: the
//! folders local paths open under, the S3 profiles and their credentials,
//! the raw defaults, and the memory limit. Requests name an S3 profile and a
//! key, never an endpoint or a credential, and the raw defaults never come
//! from a desktop `session.json`.
//!
//! ```toml
//! listen = "127.0.0.1:8484"
//! workers = 2
//! max_queue = 16
//! max_memory_mib = 8192
//! drain_seconds = 30
//! staging_dir = "/var/tmp/rawmakase"
//! data_dirs = ["/srv/rawmakase/data"]
//! input_roots = ["/srv/photos"]
//! output_roots = ["/srv/exports"]
//! auth_token_env = "RAWMAKASE_SERVER_TOKEN"
//!
//! [raw_defaults]
//! master = { kind = "adobe" }
//!
//! [s3_profiles.exports]
//! endpoint = "https://s3.us-east-1.amazonaws.com"
//! bucket = "my-exports"
//! region = "us-east-1"
//! access_key_id_env = "EXPORTS_ACCESS_KEY_ID"
//! secret_access_key_env = "EXPORTS_SECRET_ACCESS_KEY"
//! ```
use anyhow::{Context, Result, anyhow, bail, ensure};
use rawmakase_interop::raw_defaults::RawDefaults;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Default HTTP listen address: loopback only.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8484";
/// Default hard memory limit, in MiB.
pub const DEFAULT_MAX_MEMORY_MIB: u64 = 4096;
/// Default number of jobs admitted at once.
pub const DEFAULT_MAX_QUEUE: usize = 16;
/// Default drain deadline on SIGTERM, in seconds.
pub const DEFAULT_DRAIN_SECONDS: u64 = 30;

/// The configuration file as written.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    pub listen: Option<String>,
    pub workers: Option<usize>,
    pub max_queue: Option<usize>,
    pub max_memory_mib: Option<u64>,
    pub drain_seconds: Option<u64>,
    pub staging_dir: Option<PathBuf>,
    /// Data folders whose camera profiles, lens profiles and Lensfun database
    /// (in the first) jobs use. Without it, the command line's own.
    pub data_dirs: Option<Vec<PathBuf>>,
    pub input_roots: Vec<PathBuf>,
    pub output_roots: Vec<PathBuf>,
    pub gpu: bool,
    /// AI Denoise's installed model pack. Without it, jobs that need AI
    /// Denoise are refused.
    pub ai_denoise_model: Option<PathBuf>,
    /// AI Upscale's installed model pack. Without it, jobs that need AI
    /// Upscale are refused.
    pub ai_upscale_model: Option<PathBuf>,
    pub max_s3_source_mib: Option<u64>,
    /// The environment variable holding the bearer token HTTP clients send.
    pub auth_token_env: Option<String>,
    pub raw_defaults: RawDefaults,
    pub s3_profiles: BTreeMap<String, S3ProfileConfig>,
}

/// One S3 profile as written. Each credential is given inline or, better,
/// as the name of an environment variable holding it.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct S3ProfileConfig {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    #[serde(default)]
    pub path_style: bool,
    /// Whether the provider enforces `If-None-Match: *`. A profile that says
    /// no refuses every no-clobber write at capture.
    #[serde(default = "yes")]
    pub if_none_match: bool,
    #[serde(default)]
    pub access_key_id: Option<String>,
    #[serde(default)]
    pub access_key_id_env: Option<String>,
    #[serde(default)]
    pub secret_access_key: Option<String>,
    #[serde(default)]
    pub secret_access_key_env: Option<String>,
    #[serde(default)]
    pub session_token_env: Option<String>,
}

impl std::fmt::Debug for S3ProfileConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3ProfileConfig")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

fn yes() -> bool {
    true
}

impl FileConfig {
    /// Reads the configuration file at `path`.
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading server config {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("in server config {}", path.display()))
    }

    /// Parses configuration text.
    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// The S3 profiles, with credentials read from the environment through
    /// `env`, each refused if incomplete.
    pub fn s3_profiles(
        &self,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Vec<rawmakase_s3::Profile>> {
        self.s3_profiles
            .iter()
            .map(|(name, p)| {
                let secret =
                    |inline: &Option<String>, var: &Option<String>, what: &str| match (inline, var)
                    {
                        (Some(_), Some(_)) => {
                            bail!("S3 profile {name:?} gives {what} both inline and as _env")
                        }
                        (Some(v), None) => Ok(v.clone()),
                        (None, Some(var)) => env(var).ok_or_else(|| {
                            anyhow!("S3 profile {name:?}: environment variable {var} is not set")
                        }),
                        (None, None) => bail!("S3 profile {name:?} has no {what}"),
                    };
                let profile = rawmakase_s3::Profile {
                    name: name.clone(),
                    endpoint: p.endpoint.clone(),
                    bucket: p.bucket.clone(),
                    region: p.region.clone(),
                    path_style: p.path_style,
                    capabilities: rawmakase_s3::Capabilities {
                        if_none_match: p.if_none_match,
                    },
                    credentials: rawmakase_s3::Credentials {
                        access_key_id: secret(
                            &p.access_key_id,
                            &p.access_key_id_env,
                            "access_key_id",
                        )?,
                        secret_access_key: secret(
                            &p.secret_access_key,
                            &p.secret_access_key_env,
                            "secret_access_key",
                        )?,
                        session_token: match &p.session_token_env {
                            Some(var) => Some(env(var).ok_or_else(|| {
                                anyhow!(
                                    "S3 profile {name:?}: environment variable {var} is not set"
                                )
                            })?),
                            None => None,
                        },
                    },
                };
                profile.validate().map_err(|e| anyhow!("{e}"))?;
                Ok(profile)
            })
            .collect()
    }

    /// The listen address, refusing one off this computer without a token:
    /// a job reads and writes files under the configured roots and uses the
    /// S3 profiles' credentials.
    pub fn listen_addr(&self, token: Option<&str>) -> Result<SocketAddr> {
        let text = self.listen.as_deref().unwrap_or(DEFAULT_LISTEN);
        let addr: SocketAddr = text
            .parse()
            .with_context(|| format!("listen address {text:?} is not IP:port"))?;
        ensure!(
            addr.ip().is_loopback() || token.is_some(),
            "listening on {addr} (not loopback) needs auth_token_env: anyone who can reach it could render the configured folders and use the S3 credentials"
        );
        Ok(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profiles_with_credentials_from_the_environment() {
        let config = FileConfig::parse(
            r#"
            input_roots = ["/in"]
            [raw_defaults]
            camera_overrides = true
            lens_profile_corrections = true
            remove_chromatic_aberration = true
            apply_aspect_marker = true
            [s3_profiles.out]
            endpoint = "http://127.0.0.1:9000"
            bucket = "b"
            region = "us-east-1"
            path_style = true
            if_none_match = false
            access_key_id_env = "KEY"
            secret_access_key = "inline-secret"
            "#,
        )
        .unwrap();
        assert!(config.raw_defaults.camera_overrides);
        assert!(config.raw_defaults.lens_profile_corrections);
        assert!(config.raw_defaults.remove_chromatic_aberration);
        assert!(config.raw_defaults.apply_aspect_marker);
        let env = |name: &str| (name == "KEY").then(|| "AKIA".to_string());
        let profiles = config.s3_profiles(&env).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "out");
        assert_eq!(profiles[0].credentials.access_key_id, "AKIA");
        assert!(!profiles[0].capabilities.if_none_match);
        // The secret never reaches a debug print.
        assert!(!format!("{:?}", config.s3_profiles["out"]).contains("inline-secret"));
        assert!(!format!("{:?}", profiles[0]).contains("inline-secret"));
    }

    #[test]
    fn refuses_missing_credentials_and_unknown_keys() {
        let config = FileConfig::parse(
            r#"
            [s3_profiles.out]
            endpoint = "http://127.0.0.1:9000"
            bucket = "b"
            region = "r"
            access_key_id_env = "MISSING"
            secret_access_key_env = "MISSING"
            "#,
        )
        .unwrap();
        let err = config.s3_profiles(&|_| None).unwrap_err().to_string();
        assert!(err.contains("MISSING"), "{err}");
        assert!(FileConfig::parse("raw_defaults_typo = 1").is_err());
    }

    #[test]
    fn refuses_a_public_listen_address_without_a_token() {
        let config = FileConfig::parse(r#"listen = "0.0.0.0:8484""#).unwrap();
        assert!(config.listen_addr(None).is_err());
        assert!(config.listen_addr(Some("t")).is_ok());
        assert!(FileConfig::default().listen_addr(None).is_ok());
    }
}
