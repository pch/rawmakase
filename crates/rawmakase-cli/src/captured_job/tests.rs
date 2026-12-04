use super::*;
use rawmakase_engine::develop::ExportBackend;
use std::sync::atomic::AtomicBool;

const CHART: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/corpus/charts/synthetic-d65.dng"
);

struct Setup {
    dir: tempfile::TempDir,
    input: AllowedRoots,
    output: AllowedRoots,
    s3: S3ProfileRegistry,
    memory: MemoryLimiter,
    assets: Arc<AssetSnapshot>,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for d in ["in", "out", "data", "staging"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        std::fs::copy(CHART, dir.path().join("in/chart.dng")).unwrap();
        let input = AllowedRoots::from_dirs(&[dir.path().join("in")]).unwrap();
        let output = AllowedRoots::from_dirs(&[dir.path().join("out")]).unwrap();
        let assets = Arc::new(AssetSnapshot::capture(
            &[dir.path().join("data")],
            RawDefaults::default(),
        ));
        Self {
            dir,
            input,
            output,
            s3: S3ProfileRegistry::default(),
            memory: MemoryLimiter::new(2048 << 20, 4),
            assets,
        }
    }

    fn staging(&self) -> PathBuf {
        self.dir.path().join("staging")
    }

    fn capture(&self, request: serde_json::Value) -> Result<CapturedJob, CaptureError> {
        let request: RenderRequest = serde_json::from_value(request).unwrap();
        let staging = self.staging();
        capture_job(
            &request,
            &CaptureContext {
                input_roots: &self.input,
                output_roots: &self.output,
                s3: &self.s3,
                assets: Arc::clone(&self.assets),
                build: BuildIdentity {
                    version: "test".into(),
                    build_id: "test".into(),
                    gpu: false,
                },
                memory: &self.memory,
                ai_denoise_model_dir: None,
                ai_denoise_provider: Provider::default(),
                staging_dir: &staging,
            },
            Cancel::NEVER,
        )
    }

    fn env(&self) -> ExecutionEnv {
        ExecutionEnv {
            memory: self.memory.clone(),
            backend: Arc::new(ExportBackend::cpu_only()),
            s3: Arc::new(S3ProfileRegistry::default()),
            staging_dir: self.staging(),
            decode_cache: None,
            fit_cache: FitCache::none(),
            ai_denoise: None,
            max_s3_source_bytes: 1 << 20,
            before_render_hook: None,
        }
    }
}

fn request(output: &str, exposure: Option<f32>) -> serde_json::Value {
    serde_json::json!({
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "local", "path": output},
        "exposure": exposure,
        "max_edge": 48,
    })
}

#[test]
fn digests_are_deterministic_and_separate_render_from_destination() {
    let s = Setup::new();
    let a = s.capture(request("a.png", Some(0.5))).unwrap();
    let again = s.capture(request("a.png", Some(0.5))).unwrap();
    assert_eq!(a.render_digest, again.render_digest);
    assert_eq!(a.job_digest, again.job_digest);
    // Another destination renders the same pixels.
    let b = s.capture(request("b.png", Some(0.5))).unwrap();
    assert_eq!(a.render_digest, b.render_digest);
    assert_ne!(a.job_digest, b.job_digest);
    // Another edit renders other pixels.
    let brighter = s.capture(request("a.png", Some(1.0))).unwrap();
    assert_ne!(a.render_digest, brighter.render_digest);
    // The same bytes under another name are the same source.
    std::fs::copy(CHART, s.dir.path().join("in/copy.dng")).unwrap();
    let mut renamed = request("a.png", Some(0.5));
    renamed["source"]["path"] = "copy.dng".into();
    assert_eq!(a.render_digest, s.capture(renamed).unwrap().render_digest);
    // Another output format too.
    let jpeg = s.capture(request("a.jpg", Some(0.5))).unwrap();
    assert_ne!(a.render_digest, jpeg.render_digest);
}

#[test]
fn the_asset_snapshot_ignores_profiles_imported_after_capture() {
    let s = Setup::new();
    let before = s.capture(request("a.png", None)).unwrap();
    // A camera profile and a lens profile land in the data folder later.
    let data = s.dir.path().join("data");
    std::fs::create_dir_all(data.join("camera-profiles")).unwrap();
    std::fs::create_dir_all(data.join("lens-profiles")).unwrap();
    std::fs::write(data.join("camera-profiles/new.dcp"), b"not really a dcp").unwrap();
    std::fs::write(data.join("lens-profiles/new.lcp"), b"<x/>").unwrap();
    let after = s.capture(request("a.png", None)).unwrap();
    assert_eq!(before.render_digest, after.render_digest);
    assert_eq!(
        after.assets.camera_profiles.content_digest(),
        s.assets.camera_profiles.content_digest()
    );
    // A fresh snapshot sees them, and its digest says so.
    let fresh = AssetSnapshot::capture(&[data], RawDefaults::default());
    assert_ne!(
        fresh.camera_profiles.content_digest(),
        s.assets.camera_profiles.content_digest()
    );
}

#[test]
fn execution_renders_what_was_captured_even_if_the_file_changes() {
    let s = Setup::new();
    let job = s.capture(request("a.png", None)).unwrap();
    // Replace the source with garbage after capture: the job carries its own
    // copy, so the render neither reads the new bytes nor fails.
    std::fs::write(s.dir.path().join("in/chart.dng"), b"replaced").unwrap();
    let flag = AtomicBool::new(false);
    let report = execute_job(&job, &s.env(), Cancel::new(&flag));
    assert_eq!(report.status, JobStatus::Completed, "{report:?}");
    assert!(s.dir.path().join("out/a.png").is_file());
    assert_eq!(
        report.render_digest.as_deref(),
        Some(job.render_digest.as_str())
    );
    assert_eq!(s.memory.snapshot().used_bytes, 0);
}

#[test]
fn a_cancelled_job_reports_cancelled_and_writes_nothing() {
    let s = Setup::new();
    let job = s.capture(request("a.png", None)).unwrap();
    let flag = AtomicBool::new(true);
    let report = execute_job(&job, &s.env(), Cancel::new(&flag));
    assert_eq!(report.status, JobStatus::Cancelled);
    assert!(!s.dir.path().join("out/a.png").exists());
}

#[test]
fn no_clobber_on_a_profile_without_if_none_match_is_refused_at_capture() {
    let mut s = Setup::new();
    let profile = rawmakase_s3::Profile {
        name: "weak".into(),
        endpoint: "http://127.0.0.1:9".into(),
        bucket: "b".into(),
        region: "us-east-1".into(),
        path_style: true,
        capabilities: rawmakase_s3::Capabilities {
            if_none_match: false,
        },
        credentials: rawmakase_s3::Credentials {
            access_key_id: "k".into(),
            secret_access_key: "s".into(),
            session_token: None,
        },
    };
    s.s3.insert(S3Client::new(profile, rawmakase_s3::TransferConfig::default()).unwrap())
        .unwrap();
    let to_s3 = |overwrite: bool| {
        serde_json::json!({
            "source": {"kind": "local", "path": "chart.dng"},
            "destination": {"kind": "s3", "profile": "weak", "key": "out/a.jpg"},
            "overwrite": overwrite,
        })
    };
    let err = s.capture(to_s3(false)).unwrap_err();
    assert_eq!(err.code(), "unsupported_capability", "{err}");
    // Overwriting needs no precondition, so it is allowed.
    assert!(s.capture(to_s3(true)).is_ok());
    let unknown = serde_json::json!({
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "s3", "profile": "nope", "key": "a.jpg"},
    });
    assert_eq!(s.capture(unknown).unwrap_err().code(), "invalid_request");
}

#[test]
fn requests_carry_no_credentials_or_endpoints() {
    // Unknown fields (an endpoint, a secret) are refused outright.
    let with_secret = serde_json::json!({
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "s3", "profile": "p", "key": "k.jpg"},
        "secret_access_key": "x",
    });
    assert!(serde_json::from_value::<RenderRequest>(with_secret).is_err());
    // So are unknown fields inside the source and the destination.
    let with_endpoint = serde_json::json!({
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "s3", "profile": "p", "key": "k.jpg", "endpoint": "https://other"},
    });
    assert!(serde_json::from_value::<RenderRequest>(with_endpoint).is_err());
    let misspelled = serde_json::json!({
        "source": {"kind": "s3", "profile": "p", "key": "k.dng", "Etag": "\"abc\""},
        "destination": {"kind": "local", "path": "k.jpg"},
    });
    assert!(serde_json::from_value::<RenderRequest>(misspelled).is_err());
}
