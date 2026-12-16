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
fn captures_refuse_recipes_with_active_extension_filters() {
    let s = Setup::new();
    let mut r = rawmakase_model::model::recipe::Recipe::default();
    r.filters
        .push(rawmakase_model::model::filters::FilterInstance {
            instance_id: "f1".into(),
            extension_id: "dev.test.ext".into(),
            filter_id: "grain".into(),
            enabled: true,
            stage: rawmakase_model::model::filters::FilterStage::Finish,
            params_version: 1,
            seed: 1,
            params: Default::default(),
        });
    let recipe_path = s.dir.path().join("in/with-filter.json");
    std::fs::write(
        &recipe_path,
        rawmakase_model::model::saved_format::to_text(&r),
    )
    .unwrap();
    let mut req = request("out.png", None);
    req["recipe"] = serde_json::json!({"kind": "local", "path": "with-filter.json"});
    let err = s
        .capture(req)
        .expect_err("active extension filters must be refused before queueing");
    assert_eq!(err.http_status(), 422);
    assert_eq!(err.code(), "uncarried_extension_filters");
    assert_eq!(JobReport::rejected(None, &err).http_status(), 422);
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

#[test]
fn xmp_with_ai_denoise_is_refused_at_capture_without_model() {
    const TABLE: &str = "n5000pY/cquVcVffup(T[k}as/H+T2Yttj4-p(NGE{9TVjT]|osF/bt%r%UblZt.U[G3wO:M|ePG#z7'`-7|/`1y`goF:3ufXr8G$ROCv|ed]3z2@V@b`/Moy`c#m3O)kVyC[IqrR'ir=AdrQSzz.LrD%L6ag4+^t79$R*a{37VKHvDy%-(t6I:Or@=@hV*TGSApKx!2U(%jJfygtB{{m89ZVNNr(Uuxv:GeD*:SD|bLsTYMlJKVluiW2tRyNX^^ij=SzPFks8D`jc^HG-pa{K`S{E+`Sl7umBWxkvl-W%X}ozm1)V]bRIq.O$T.CC{}peAZWo'wIY+K0FW(*{$|vhfB(:(RtHMv}@`Ogj36gKA0c5vA/G+0";
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    photoshop:SidecarForExtension="ARW"
    crs:Version="18.7"
    crs:ProcessVersion="15.4"
    crs:AllowFilters="1"
    crs:Table_BACB028467919733C28B990B0C544192="{TABLE}">
   <crs:FilterList rdf:parseType="Resource">
    <crs:Filters>
     <rdf:Seq>
      <rdf:li>
       <rdf:Description
        crs:Name="Enhance"
        crs:FilterID="1"
        crs:CompressedSettings="BACB028467919733C28B990B0C544192"/>
      </rdf:li>
     </rdf:Seq>
    </crs:Filters>
   </crs:FilterList>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
    );
    let s = Setup::new();
    let mut req = request("ai.png", None);
    req["xmp"] = serde_json::json!({ "inline": xmp });
    let err = s.capture(req).unwrap_err();
    assert_eq!(err.code(), "missing_model", "{err}");
    assert_eq!(err.http_status(), 422);
}

#[test]
fn xmp_enabling_detail_panel_over_ai_denoise_recipe_is_detected_at_capture() {
    use rawmakase_model::model::ai_denoise::AiDenoise;
    use rawmakase_model::model::panels::{Panel, PanelState};
    let s = Setup::new();
    let mut recipe = Recipe {
        ai_denoise: AiDenoise {
            enabled: true,
            amount: 0.5,
        },
        ..Recipe::default()
    };
    recipe.panels.set(Panel::Detail, PanelState::Off);
    assert!(!recipe.as_rendered().ai_denoise.renders());
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7"
    crs:ProcessVersion="15.4"
    crs:EnableDetail="True"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let mut req = request("ai-detail.png", None);
    req["recipe"] = serde_json::json!({ "inline": saved_format::to_text(&recipe) });
    req["xmp"] = serde_json::json!({ "inline": xmp });
    let err = s.capture(req).unwrap_err();
    assert_eq!(err.code(), "missing_model", "{err}");
    assert_eq!(err.http_status(), 422);

    // A plain XMP without `EnableDetail="True"` leaves the Detail panel off,
    // so AI Denoise will not render and capture succeeds without a model.
    let plain_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7"
    crs:ProcessVersion="15.4"
    crs:Contrast2012="+10"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let mut plain_req = request("ai-detail-off.png", None);
    plain_req["recipe"] = serde_json::json!({ "inline": saved_format::to_text(&recipe) });
    plain_req["xmp"] = serde_json::json!({ "inline": plain_xmp });
    let captured = s.capture(plain_req).unwrap();
    assert!(captured.ai_denoise.is_none());
}

#[test]
fn local_no_clobber_race_during_publish_reports_conflict_409() {
    let s = Setup::new();
    let job = s.capture(request("race.png", None)).unwrap();
    // Another writer takes the destination between capture and publish.
    std::fs::write(s.dir.path().join("out/race.png"), b"existing").unwrap();
    let report = execute_job(&job, &s.env(), Cancel::NEVER);
    assert_eq!(report.status, JobStatus::UploadFailed, "{report:?}");
    assert_eq!(report.error_code.as_deref(), Some("destination_conflict"));
    assert_eq!(report.http_status(), 409);
    assert!(report.rendered.completed);
    assert_eq!(
        std::fs::read(s.dir.path().join("out/race.png")).unwrap(),
        b"existing"
    );
}

#[test]
fn explicit_monochrome_profile_follows_profile_treatment() {
    use base64::Engine as _;
    let s = Setup::new();
    let mono_look = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><r:Description xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/" c:PresetType="Look" c:UUID="0123456789ABCDEF0123456789ABCDEF" c:ConvertToGrayscale="True" c:LookTable="0123456789ABCDEF0123456789ABCDEF" c:Table_0123456789ABCDEF0123456789ABCDEF="`0000kHl/-pLqAfD9'Mzovcb8X?'L0.#*Q68Jzd@vN4|q[zR%-"><c:Name><r:Alt><r:li xml:lang="x-default">Test Monochrome</r:li></r:Alt></c:Name></r:Description></r:RDF></x:xmpmeta>"#;
    let mut req = request("mono.png", None);
    req["profile"] = serde_json::json!({
        "ext": "xmp",
        "base64": base64::engine::general_purpose::STANDARD.encode(mono_look.as_bytes()),
    });
    let job = s.capture(req).unwrap();
    let report = execute_job(&job, &s.env(), Cancel::NEVER);
    assert_eq!(report.status, JobStatus::Completed, "{report:?}");
    let out_bytes = std::fs::read(s.dir.path().join("out/mono.png")).unwrap();
    let decoded = image::load_from_memory(&out_bytes).unwrap().to_rgb8();
    // Every pixel of the D65 color chart must now be neutral gray (R == G == B).
    assert!(
        decoded.pixels().all(|p| p[0] == p[1] && p[1] == p[2]),
        "explicit monochrome profile did not switch treatment to Black & White"
    );
}

#[test]
fn profile_size_limit_matches_model_limit() {
    let s = Setup::new();
    let over = rawmakase_model::camera_profiles::catalogue::MAX_BYTES as usize + 1;
    let oversized_path = s.dir.path().join("in/huge.dcp");
    std::fs::write(&oversized_path, vec![0u8; over]).unwrap();
    let mut req = request("out.png", None);
    req["profile"] = serde_json::json!({ "path": "huge.dcp" });
    assert!(s.capture(req).is_err());
}

#[test]
fn sidecar_xmp_beside_relative_source_changes_digest_from_preset_xmp() {
    let s = Setup::new();
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="15.4"
    crs:ProcessVersion="15.4"
    crs:Exposure2012="+0.50"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(s.dir.path().join("in/chart.xmp"), xmp).unwrap();
    std::fs::write(s.dir.path().join("in/preset.xmp"), xmp).unwrap();

    let mut sidecar_req = request("sidecar.png", None);
    sidecar_req["xmp"] = serde_json::json!({ "path": "chart.xmp" });
    let sidecar_job = s.capture(sidecar_req).unwrap();

    let mut preset_req = request("sidecar.png", None);
    preset_req["xmp"] = serde_json::json!({ "path": "preset.xmp" });
    let preset_job = s.capture(preset_req).unwrap();

    assert!(sidecar_job.edit.xmp.as_ref().unwrap().preset.photo_settings);
    assert!(!preset_job.edit.xmp.as_ref().unwrap().preset.photo_settings);
    assert_ne!(sidecar_job.render_digest, preset_job.render_digest);
    assert_ne!(sidecar_job.job_digest, preset_job.job_digest);
}

#[test]
fn capture_refuses_uncarried_film_dust_map() {
    use rawmakase_model::model::film_dust::{FilmDust, FilmDustAsset};
    let recipe = Recipe {
        film_dust: FilmDust {
            enabled: true,
            sensitivity: 50.,
            asset: Some(FilmDustAsset {
                id: format!("sha256:{}", "a".repeat(64)),
                width: 100,
                height: 80,
                manifest_sha256: "b".repeat(64),
                within_contract: true,
                unknown: Default::default(),
            }),
            excluded: Vec::new(),
            unknown: Default::default(),
        },
        ..Default::default()
    };
    let err = validate_no_uncarried_mask_assets(&recipe).unwrap_err();
    assert_eq!(err.http_status(), 422);
    assert_eq!(err.code(), "uncarried_mask_assets");
    assert_eq!(
        err,
        CaptureError::UncarriedMaskAssets {
            bitmap_count: 0,
            patch_count: 0,
            dust_map_count: 1,
        }
    );
}
