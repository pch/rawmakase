//! End-to-end tests of the standalone `rawmakase-cli` binary across its
//! file-only subcommands.
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rawmakase-cli")
}

fn chart_path() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng")
}

fn lensfun_archive() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/lensfun/good.tar.bz2")
}

fn cli(data: &Path, cache: &Path, local: &Path) -> Command {
    let mut cmd = Command::new(bin());
    // Isolate all platform data/local-data/cache roots: macOS resolves
    // `local_data_dir()` under `HOME`, Linux under `XDG_DATA_HOME`, and Windows
    // under `LOCALAPPDATA`.
    cmd.env("HOME", local)
        .env("RAWMAKASE_DATA_DIR", data)
        .env("RAWMAKASE_CACHE_DIR", cache)
        .env("XDG_DATA_HOME", local)
        .env("LOCALAPPDATA", local);
    cmd
}

#[test]
fn version_matches_workspace_release() -> Result<()> {
    let out = Command::new(bin()).arg("--version").output()?;
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout)?;
    assert!(
        text.contains(rawmakase_export::build_info::VERSION),
        "unexpected --version: {text}"
    );
    Ok(())
}

#[test]
fn render_and_render_batch_develop_files_and_refuse_catalog() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photo = temp.path().join("chart.dng");
    std::fs::copy(chart_path(), &photo)?;

    // Refuses `--catalog` at argument parsing time.
    let denied = cli(&data, &cache, &local)
        .args([
            "render",
            photo.to_str().unwrap(),
            temp.path().join("denied.jpg").to_str().unwrap(),
            "--catalog",
            "photos.rawmakase",
        ])
        .output()?;
    assert!(!denied.status.success());

    // Single file render with `--exposure` and `--max-edge`.
    let rendered = temp.path().join("out.jpg");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            photo.to_str().unwrap(),
            rendered.to_str().unwrap(),
            "--exposure",
            "0.5",
            "--max-edge",
            "64",
            "--quality",
            "85",
        ])
        .output()?;
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(rendered.is_file());
    let img = image::open(&rendered)?;
    assert!(img.width().max(img.height()) <= 64);

    // `render-batch` develops the photo once for multiple XMP presets.
    let xmp = temp.path().join("bright.xmp");
    std::fs::write(
        &xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+0.80"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Bright</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )?;
    let batch_out = temp.path().join("batch.png");
    let jobs = temp.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([{
            "xmp": xmp,
            "output": batch_out,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            photo.to_str().unwrap(),
            jobs.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(batch_out.is_file());
    Ok(())
}

/// `--sidecar` on `render`, `"sidecar"` on `render-batch`, and `"sidecar"` on
/// `worker` all read an XMP kept in another folder under photo-settings rules
/// even without `photoshop:SidecarForExtension`.
#[test]
fn sidecar_in_another_folder_works_across_render_batch_and_worker() -> Result<()> {
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photos = temp.path().join("photos");
    let settings = temp.path().join("settings");
    let out_dir = temp.path().join("out");
    std::fs::create_dir_all(&photos)?;
    std::fs::create_dir_all(&settings)?;
    std::fs::create_dir_all(&out_dir)?;

    let photo = photos.join("DSC_0001.dng");
    std::fs::copy(chart_path(), &photo)?;

    // Photo sidecar without `photoshop:SidecarForExtension`, with `Adobe Standard`
    // (must fall back to RAWmakase Standard under photo-settings rules) and
    // resolved `WhiteBalance="Auto"` Temperature/Tint (must be preserved).
    let sidecar_body = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                crs:Version="15.4" crs:ProcessVersion="15.4"
                crs:CameraProfile="Adobe Standard"
                crs:WhiteBalance="Auto" crs:Temperature="6350" crs:Tint="+10"
                crs:Exposure2012="+0.50" crs:HasSettings="True">
                <crs:Preset><rdf:Description crs:Name="Provenance"/></crs:Preset>
            </rdf:Description>
        </rdf:RDF>
    </x:xmpmeta>"#;
    let sidecar = settings.join("DSC_0001.xmp");
    std::fs::write(&sidecar, sidecar_body)?;

    // 1. `rawmakase-cli render --sidecar`
    let render_out = out_dir.join("render.tif");
    let recipe_out = out_dir.join("render.recipe.json");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            photo.to_str().unwrap(),
            render_out.to_str().unwrap(),
            "--sidecar",
            sidecar.to_str().unwrap(),
            "--save-recipe",
            recipe_out.to_str().unwrap(),
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render --sidecar failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&recipe_out)?)?;
    assert_eq!(saved["recipe"]["temperature"], 6350.0);
    assert_eq!(saved["recipe"]["tint"], 10.0);

    // 2. `rawmakase-cli render-batch` with `"sidecar"`
    let batch_out = out_dir.join("batch.tif");
    let jobs = temp.path().join("sidecar_jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([{
            "sidecar": sidecar,
            "output": batch_out,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            photo.to_str().unwrap(),
            jobs.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render-batch sidecar failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(batch_out.is_file());

    // 3. `rawmakase-cli worker` with `"sidecar"`
    let mut child = cli(&data, &cache, &local)
        .arg("worker")
        .arg("--allow-root")
        .arg(temp.path())
        .arg("--allow-output-root")
        .arg(&out_dir)
        .arg("--staging-dir")
        .arg(temp.path().join("staging"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let job = serde_json::json!({
        "id": "sidecar-job",
        "source": {"kind": "local", "path": "photos/DSC_0001.dng"},
        "destination": {"kind": "local", "path": "worker.tif"},
        "sidecar": {"path": "settings/DSC_0001.xmp"},
        "max_edge": 64,
    });
    writeln!(child.stdin.take().expect("stdin"), "{job}")?;
    let out = child.wait_with_output()?;
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["status"], "completed", "{report}");
    assert!(out_dir.join("worker.tif").is_file());
    Ok(())
}

/// `render --sidecar` and `render-batch` `"sidecar"` skip unsupported AI heal
/// spots (`heal_patchmatch`) with stderr warnings by default and refuse them
/// with `--strict`; `worker` `"sidecar"` remains strict.
#[test]
fn sidecar_with_heal_patchmatch_warns_by_default_and_refuses_under_strict() -> Result<()> {
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photos = temp.path().join("photos");
    let settings = temp.path().join("settings");
    let out_dir = temp.path().join("out");
    std::fs::create_dir_all(&photos)?;
    std::fs::create_dir_all(&settings)?;
    std::fs::create_dir_all(&out_dir)?;

    let photo = photos.join("DSC_0002.dng");
    std::fs::copy(chart_path(), &photo)?;

    let sidecar = settings.join("DSC_0002.xmp");
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7" crs:ProcessVersion="15.4"
    crs:Exposure2012="+0.30" crs:HasSettings="True">
   <crs:RetouchAreas><rdf:Seq>
    <rdf:li><rdf:Description crs:SpotType="heal_patchmatch" crs:SourceState="sourceAutoComputed" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.5" crs:Y="0.5" crs:SizeX="0.04" crs:SizeY="0.04"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:RetouchAreas>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
    )?;

    // 1. Default `render --sidecar`: succeeds and prints warning to stderr.
    let render_out = out_dir.join("lenient.tif");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            photo.to_str().unwrap(),
            render_out.to_str().unwrap(),
            "--sidecar",
            sidecar.to_str().unwrap(),
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render --sidecar should succeed leniently:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(&format!(
            "{}: Spot 1: heal_patchmatch spots need AI (not supported)",
            render_out.display()
        )),
        "expected output-prefixed warning on stderr, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(render_out.is_file());

    // 2. `render --sidecar --strict`: refuses and writes no output.
    let strict_out = out_dir.join("strict.tif");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            photo.to_str().unwrap(),
            strict_out.to_str().unwrap(),
            "--sidecar",
            sidecar.to_str().unwrap(),
            "--strict",
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("heal_patchmatch"));
    assert!(!strict_out.exists());

    // 3. `render-batch` default vs `--strict`.
    let batch_lenient = out_dir.join("batch-lenient.tif");
    let jobs = temp.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([{
            "sidecar": sidecar,
            "output": batch_lenient,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            photo.to_str().unwrap(),
            jobs.to_str().unwrap(),
        ])
        .output()?;
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("Spot 1: heal_patchmatch spots need AI (not supported)")
    );
    assert!(batch_lenient.is_file());

    let batch_strict = out_dir.join("batch-strict.tif");
    let jobs_strict = temp.path().join("jobs-strict.json");
    std::fs::write(
        &jobs_strict,
        serde_json::to_string(&serde_json::json!([{
            "sidecar": sidecar,
            "output": batch_strict,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            photo.to_str().unwrap(),
            jobs_strict.to_str().unwrap(),
            "--strict",
        ])
        .output()?;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("heal_patchmatch"));
    assert!(!batch_strict.exists());

    // 4. `worker` `"sidecar"` stays strict and fails the job.
    let mut child = cli(&data, &cache, &local)
        .arg("worker")
        .arg("--allow-root")
        .arg(temp.path())
        .arg("--allow-output-root")
        .arg(&out_dir)
        .arg("--staging-dir")
        .arg(temp.path().join("staging"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let job = serde_json::json!({
        "id": "patchmatch-job",
        "source": {"kind": "local", "path": "photos/DSC_0002.dng"},
        "destination": {"kind": "local", "path": "worker-strict.tif"},
        "sidecar": {"path": "settings/DSC_0002.xmp"},
        "max_edge": 64,
    });
    writeln!(child.stdin.take().expect("stdin"), "{job}")?;
    let out = child.wait_with_output()?;
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["status"], "render_failed", "{report}");
    assert!(
        report["error"]
            .as_str()
            .is_some_and(|e| e.contains("heal_patchmatch")),
        "{report}"
    );
    assert!(!out_dir.join("worker-strict.tif").exists());
    Ok(())
}

/// Ignored Kelvin white balance on a rendered file (`Applied::skipped`) is
/// reported across `render --xmp`, `render-batch` (`"xmp"`), and `worker`
/// (`"sidecar"` and `"xmp"` in `rendered.notices`).
#[test]
fn kelvin_white_balance_on_rendered_file_is_reported_across_render_batch_and_worker() -> Result<()>
{
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photos = temp.path().join("photos");
    let settings = temp.path().join("settings");
    let out_dir = temp.path().join("out");
    std::fs::create_dir_all(&photos)?;
    std::fs::create_dir_all(&settings)?;
    std::fs::create_dir_all(&out_dir)?;

    // Produce a small rendered JPEG input from the synthetic chart.
    let rendered_jpg = photos.join("rendered.jpg");
    let prep = cli(&data, &cache, &local)
        .args([
            "render",
            chart_path().to_str().unwrap(),
            rendered_jpg.to_str().unwrap(),
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(
        prep.status.success(),
        "prep render failed:\n{}",
        String::from_utf8_lossy(&prep.stderr)
    );

    let kelvin_xmp = settings.join("kelvin.xmp");
    std::fs::write(
        &kelvin_xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:Version="15.4" crs:ProcessVersion="15.4"
   crs:WhiteBalance="Custom" crs:Temperature="6350" crs:Tint="+10"
   crs:Exposure2012="+0.25" crs:HasSettings="True"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )?;
    let expected = "Temperature in Kelvin applies to RAW files only";

    // 1. `rawmakase-cli render --xmp`
    let render_out = out_dir.join("xmp.tif");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            rendered_jpg.to_str().unwrap(),
            render_out.to_str().unwrap(),
            "--xmp",
            kelvin_xmp.to_str().unwrap(),
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render --xmp failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!("{}: {expected}", render_out.display())),
        "expected Kelvin WB notice on stderr, got: {stderr}"
    );

    // 2. `rawmakase-cli render-batch` with `"xmp"`
    let batch_out = out_dir.join("batch-xmp.tif");
    let jobs = temp.path().join("kelvin_jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([{
            "xmp": kelvin_xmp,
            "output": batch_out,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            rendered_jpg.to_str().unwrap(),
            jobs.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render-batch xmp failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!("{}: {expected}", batch_out.display())),
        "expected Kelvin WB notice on stderr, got: {stderr}"
    );

    // 3. `rawmakase-cli worker` with `"sidecar"`, `"xmp"`, and both combined
    // (combined `sidecar` + `xmp` must emit the notice only once).
    for (id, set_sidecar, set_xmp, dest) in [
        ("worker-sidecar-kelvin", true, false, "worker-sidecar.tif"),
        ("worker-xmp-kelvin", false, true, "worker-xmp.tif"),
        ("worker-both-kelvin", true, true, "worker-both.tif"),
    ] {
        let mut child = cli(&data, &cache, &local)
            .arg("worker")
            .arg("--allow-root")
            .arg(temp.path())
            .arg("--allow-output-root")
            .arg(&out_dir)
            .arg("--staging-dir")
            .arg(temp.path().join("staging"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut job = serde_json::json!({
            "id": id,
            "source": {"kind": "local", "path": "photos/rendered.jpg"},
            "destination": {"kind": "local", "path": dest},
            "max_edge": 64,
        });
        if set_sidecar {
            job["sidecar"] = serde_json::json!({"path": "settings/kelvin.xmp"});
        }
        if set_xmp {
            job["xmp"] = serde_json::json!({"path": "settings/kelvin.xmp"});
        }
        writeln!(child.stdin.take().expect("stdin"), "{job}")?;
        let out = child.wait_with_output()?;
        assert!(out.status.success(), "{out:?}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(report["status"], "completed", "{report}");
        let notices = report["rendered"]["notices"]
            .as_array()
            .expect("rendered.notices array");
        assert_eq!(
            notices
                .iter()
                .filter(|n| n.as_str() == Some(expected))
                .count(),
            1,
            "expected exactly one Kelvin WB notice for {id}, got: {report}"
        );
    }

    // 4. Combined `--sidecar` + `--xmp` on `render` and `render-batch` emit
    // the ignored-Kelvin notice once per output rather than twice.
    let both_out = out_dir.join("both.tif");
    let out = cli(&data, &cache, &local)
        .args([
            "render",
            rendered_jpg.to_str().unwrap(),
            both_out.to_str().unwrap(),
            "--sidecar",
            kelvin_xmp.to_str().unwrap(),
            "--xmp",
            kelvin_xmp.to_str().unwrap(),
            "--max-edge",
            "64",
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render --sidecar --xmp failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.matches(expected).count(),
        1,
        "expected one Kelvin WB notice on stderr, got: {stderr}"
    );

    let batch_both_out = out_dir.join("batch-both.tif");
    let both_jobs = temp.path().join("kelvin_both_jobs.json");
    std::fs::write(
        &both_jobs,
        serde_json::to_string(&serde_json::json!([{
            "sidecar": kelvin_xmp,
            "xmp": kelvin_xmp,
            "output": batch_both_out,
            "max_edge": 64
        }]))?,
    )?;
    let out = cli(&data, &cache, &local)
        .args([
            "render-batch",
            rendered_jpg.to_str().unwrap(),
            both_jobs.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "render-batch sidecar+xmp failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.matches(expected).count(),
        1,
        "expected one Kelvin WB notice on stderr, got: {stderr}"
    );
    Ok(())
}

#[test]
fn inspect_prints_decoder_version_and_json_metadata() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let out = cli(&data, &cache, &local)
        .args(["inspect", chart_path().to_str().unwrap()])
        .output()?;
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout)?;
    let (version_line, json_part) = stdout
        .split_once('\n')
        .expect("inspect outputs decoder version followed by JSON");
    assert!(!version_line.trim().is_empty());
    let parsed: serde_json::Value = serde_json::from_str(json_part)?;
    assert!(parsed.is_object(), "{parsed}");
    Ok(())
}

#[test]
fn import_profiles_lensfun_and_thumbnail_work_headless() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");

    // 1. import-profiles with a minimal 2x2x2 identity .cube LUT.
    let cube = temp.path().join("Identity.cube");
    std::fs::write(
        &cube,
        "TITLE \"Identity\"\nLUT_3D_SIZE 2\n\
         0 0 0\n1 0 0\n0 1 0\n1 1 0\n\
         0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    )?;
    let out = cli(&data, &cache, &local)
        .args(["import-profiles", cube.to_str().unwrap()])
        .output()?;
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(data.join("camera-profiles/Identity.xmp").is_file());

    // 2. import-lens-profiles refuses invalid input cleanly.
    let bad_lcp = temp.path().join("broken.lcp");
    std::fs::write(&bad_lcp, b"not an lcp")?;
    let out = cli(&data, &cache, &local)
        .args(["import-lens-profiles", bad_lcp.to_str().unwrap()])
        .output()?;
    assert!(!out.status.success());

    // 3. lensfun status -> install --from -> status -> remove.
    let out = cli(&data, &cache, &local)
        .args(["lensfun", "status"])
        .output()?;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Not installed"));

    let out = cli(&data, &cache, &local)
        .args([
            "lensfun",
            "install",
            "--from",
            lensfun_archive().to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Installed version"));

    let out = cli(&data, &cache, &local)
        .args(["lensfun", "status"])
        .output()?;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Installed:"));

    let out = cli(&data, &cache, &local)
        .args(["lensfun", "remove"])
        .output()?;
    assert!(out.status.success());

    // 4. thumbnail from a rendered JPEG.
    let src_jpg = temp.path().join("photo.jpg");
    image::RgbImage::from_pixel(320, 200, image::Rgb([120, 140, 160])).save(&src_jpg)?;
    let thumb = temp.path().join("thumb.png");
    let out = cli(&data, &cache, &local)
        .args([
            "thumbnail",
            "--size",
            "128",
            src_jpg.to_str().unwrap(),
            thumb.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let thumb_img = image::open(&thumb)?;
    assert_eq!((thumb_img.width(), thumb_img.height()), (128, 80));

    // 5. install-model --status reports cleanly inside the isolated local dir,
    //    and --from refuses an empty folder without leaving a receipt.
    let out = cli(&data, &cache, &local)
        .args(["install-model", "--status"])
        .output()?;
    assert!(out.status.success());
    let status_text = String::from_utf8(out.stdout)?;
    assert!(status_text.contains("Not installed"), "{status_text}");
    let folder_line = status_text
        .lines()
        .find_map(|line| line.strip_prefix("Folder: "))
        .expect("install-model --status must report Folder:");
    assert!(
        Path::new(folder_line).starts_with(&local),
        "install-model must stay inside the isolated temp root {}, got {folder_line}",
        local.display()
    );

    let empty = temp.path().join("empty-pack");
    std::fs::create_dir_all(&empty)?;
    let out = cli(&data, &cache, &local)
        .args(["install-model", "--from", empty.to_str().unwrap()])
        .output()?;
    assert!(!out.status.success());
    assert!(
        !Path::new(folder_line)
            .join(rawmakase_pack::RECEIPT)
            .exists()
    );

    Ok(())
}

/// `worker` renders the JSON-line jobs piped to it, reports each on stdout,
/// and exits once input ends and the jobs are done.
#[test]
fn worker_renders_piped_jobs_and_exits_at_end_of_input() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let (input, output) = (dir.path().join("in"), dir.path().join("out"));
    std::fs::create_dir_all(&input)?;
    std::fs::create_dir_all(&output)?;
    std::fs::copy(chart_path(), input.join("chart.dng"))?;
    let mut child = cli(
        &dir.path().join("data"),
        &dir.path().join("cache"),
        dir.path(),
    )
    .arg("worker")
    .arg("--allow-root")
    .arg(&input)
    .arg("--allow-output-root")
    .arg(&output)
    .arg("--staging-dir")
    .arg(dir.path().join("staging"))
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .spawn()?;
    let job = serde_json::json!({
        "id": "one",
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "local", "path": "chart.jpg"},
        "max_edge": 64,
    });
    writeln!(child.stdin.take().expect("stdin"), "{job}")?;
    let out = child.wait_with_output()?;
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["status"], "completed", "{report}");
    assert_eq!(report["upload"]["status"], "local_written");
    assert!(output.join("chart.jpg").is_file());
    Ok(())
}

/// `serve` answers its health check, and SIGTERM stops it cleanly.
#[cfg(unix)]
#[test]
fn serve_answers_health_and_exits_on_sigterm() -> Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("in");
    std::fs::create_dir_all(&input)?;
    let mut child = cli(
        &dir.path().join("data"),
        &dir.path().join("cache"),
        dir.path(),
    )
    .arg("serve")
    .arg("--listen")
    .arg("127.0.0.1:0")
    .arg("--allow-root")
    .arg(&input)
    .arg("--staging-dir")
    .arg(dir.path().join("staging"))
    .stderr(std::process::Stdio::piped())
    .spawn()?;
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr"));
    let mut line = String::new();
    stderr.read_line(&mut line)?;
    let addr = line
        .trim()
        .rsplit(' ')
        .next()
        .expect("listening address")
        .to_string();
    let mut stream = std::net::TcpStream::connect(&addr)?;
    stream.write_all(b"GET /v1/health HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("\"draining\":false"), "{answer}");
    let pid = libc::pid_t::try_from(child.id())?;
    // SAFETY: `pid` is our own child process.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            assert!(status.success(), "{status:?}");
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "serve did not exit after SIGTERM"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

/// `inspect` keeps its legacy two-part output by default, and `inspect --json`
/// emits a single valid JSON object on stdout with empty stderr, including
/// capture time and camera burst sequence metadata when present.
#[test]
fn inspect_default_and_json_mode() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photo = temp.path().join("chart.dng");
    std::fs::copy(chart_path(), &photo)?;

    // Legacy text+JSON mode remains backwards-compatible.
    let plain = cli(&data, &cache, &local)
        .args(["inspect", photo.to_str().unwrap()])
        .output()?;
    assert!(
        plain.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&plain.stdout),
        String::from_utf8_lossy(&plain.stderr)
    );
    let plain_stdout = String::from_utf8(plain.stdout)?;
    let plain_stderr = String::from_utf8(plain.stderr)?;
    assert!(plain_stderr.contains("Available profiles:"));
    let (first_line, rest) = plain_stdout.split_once('\n').expect("version line");
    assert!(!first_line.trim().is_empty());
    let plain_meta: serde_json::Value = serde_json::from_str(rest)?;
    assert!(plain_meta["width"].as_u64().unwrap_or(0) > 0);

    // `--json` emits a single parseable JSON object on stdout and quiet stderr.
    let json_out = cli(&data, &cache, &local)
        .args(["inspect", "--json", photo.to_str().unwrap()])
        .output()?;
    assert!(
        json_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&json_out.stdout),
        String::from_utf8_lossy(&json_out.stderr)
    );
    assert!(
        json_out.stderr.is_empty(),
        "expected empty stderr in --json mode, got: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&json_out.stdout)?;
    assert_eq!(doc["decoder_version"], first_line);
    assert_eq!(doc["metadata"]["width"], plain_meta["width"]);
    assert_eq!(doc.get("capture_time"), Some(&serde_json::Value::Null));
    assert_eq!(doc.get("location"), Some(&serde_json::Value::Null));
    assert_eq!(doc.get("sequence"), Some(&serde_json::Value::Null));
    assert!(doc["available_profiles"].is_array());
    assert!(doc["profile_dirs"].is_array());
    assert!(doc["profile_errors"].is_array());

    // Clone `synthetic-d65.dng` and append a rewritten IFD0 carrying Make="SONY",
    // Model="ILCE-7M4", an ExifIFD with DateTimeOriginal, SubSecTimeOriginal,
    // and a Sony MakerNote holding SequenceNumber (0xb04a) = 3, plus a GPS IFD.
    let burst_dng = temp.path().join("burst.dng");
    let mut bytes = std::fs::read(chart_path())?;
    assert_eq!(
        &bytes[..4],
        b"II\x2a\x00",
        "chart fixture must be little-endian TIFF"
    );
    let orig_ifd0 = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let orig_count =
        u16::from_le_bytes(bytes[orig_ifd0..orig_ifd0 + 2].try_into().unwrap()) as usize;
    let mut entries: Vec<(u16, [u8; 12])> = Vec::with_capacity(orig_count + 4);
    for i in 0..orig_count {
        let off = orig_ifd0 + 2 + i * 12;
        let raw: [u8; 12] = bytes[off..off + 12].try_into().unwrap();
        let tag = u16::from_le_bytes([raw[0], raw[1]]);
        // Replace Make, Model, ExifIFD, and GPSInfoIFD with our test values.
        if !matches!(tag, 0x010f | 0x0110 | 0x8769 | 0x8825) {
            entries.push((tag, raw));
        }
    }
    let make_entry = |tag: u16, kind: u16, count: u32, val: u32| -> (u16, [u8; 12]) {
        let mut e = [0u8; 12];
        e[0..2].copy_from_slice(&tag.to_le_bytes());
        e[2..4].copy_from_slice(&kind.to_le_bytes());
        e[4..8].copy_from_slice(&count.to_le_bytes());
        e[8..12].copy_from_slice(&val.to_le_bytes());
        (tag, e)
    };
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    let make = b"SONY\0";
    let model = b"ILCE-7M4\0";
    let dt = b"2026:12:25 10:15:30\0";
    let subsec = b"42\0";
    let make_off = bytes.len() as u32;
    bytes.extend_from_slice(make);
    let model_off = bytes.len() as u32;
    bytes.extend_from_slice(model);
    let dt_off = bytes.len() as u32;
    bytes.extend_from_slice(dt);
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    let maker_off = bytes.len() as u32;
    // Sony MakerNote (no header, 1 entry: 0xb04a SHORT count=1 value=3).
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&make_entry(0xb04a, 3, 1, 3).1);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let exif_ifd_off = bytes.len() as u32;
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&make_entry(0x9003, 2, dt.len() as u32, dt_off).1);
    bytes.extend_from_slice(&make_entry(0x927c, 7, 18, maker_off).1);
    let subsec_inline = u32::from_le_bytes([subsec[0], subsec[1], subsec[2], 0]);
    bytes.extend_from_slice(&make_entry(0x9291, 2, subsec.len() as u32, subsec_inline).1);
    bytes.extend_from_slice(&0u32.to_le_bytes());

    // GPS IFD: 37°30'0"N (37.5), 122°15'0"W (-122.25), 15.5 m above sea level.
    let push_rational = |buf: &mut Vec<u8>, num: u32, den: u32| {
        buf.extend_from_slice(&num.to_le_bytes());
        buf.extend_from_slice(&den.to_le_bytes());
    };
    let gps_lat_off = bytes.len() as u32;
    push_rational(&mut bytes, 37, 1);
    push_rational(&mut bytes, 30, 1);
    push_rational(&mut bytes, 0, 1);
    let gps_lon_off = bytes.len() as u32;
    push_rational(&mut bytes, 122, 1);
    push_rational(&mut bytes, 15, 1);
    push_rational(&mut bytes, 0, 1);
    let gps_alt_off = bytes.len() as u32;
    push_rational(&mut bytes, 31, 2);
    let gps_ifd_off = bytes.len() as u32;
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&make_entry(0x0001, 2, 2, u32::from_le_bytes(*b"N\0\0\0")).1);
    bytes.extend_from_slice(&make_entry(0x0002, 5, 3, gps_lat_off).1);
    bytes.extend_from_slice(&make_entry(0x0003, 2, 2, u32::from_le_bytes(*b"W\0\0\0")).1);
    bytes.extend_from_slice(&make_entry(0x0004, 5, 3, gps_lon_off).1);
    bytes.extend_from_slice(&make_entry(0x0005, 1, 1, 0).1);
    bytes.extend_from_slice(&make_entry(0x0006, 5, 1, gps_alt_off).1);
    bytes.extend_from_slice(&0u32.to_le_bytes());

    entries.push(make_entry(0x010f, 2, make.len() as u32, make_off));
    entries.push(make_entry(0x0110, 2, model.len() as u32, model_off));
    entries.push(make_entry(0x8769, 4, 1, exif_ifd_off));
    entries.push(make_entry(0x8825, 4, 1, gps_ifd_off));
    entries.sort_by_key(|(tag, _)| *tag);

    let new_ifd0_off = bytes.len() as u32;
    bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (_, raw) in entries {
        bytes.extend_from_slice(&raw);
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&new_ifd0_off.to_le_bytes());
    std::fs::write(&burst_dng, &bytes)?;

    let burst_out = cli(&data, &cache, &local)
        .args(["inspect", "--json", burst_dng.to_str().unwrap()])
        .output()?;
    assert!(
        burst_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&burst_out.stdout),
        String::from_utf8_lossy(&burst_out.stderr)
    );
    let burst_doc: serde_json::Value = serde_json::from_slice(&burst_out.stdout)?;
    assert_eq!(burst_doc["capture_time"], "2026-12-25T10:15:30.420");
    assert_eq!(
        burst_doc["location"],
        serde_json::json!({"lat": 37.5, "lon": -122.25, "alt": 15.5})
    );
    assert_eq!(
        burst_doc["sequence"]["camera"],
        serde_json::json!({"make": "SONY", "model": "ILCE-7M4", "serial": null})
    );
    assert_eq!(burst_doc["sequence"]["mark"]["kind"], "frame");
    assert_eq!(burst_doc["sequence"]["mark"]["frame"], 3);
    Ok(())
}

#[cfg(unix)]
#[test]
fn inspect_json_handles_non_utf8_profile_dir() -> Result<()> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let temp = tempfile::tempdir()?;
    let mut bad_bytes = temp.path().as_os_str().as_encoded_bytes().to_vec();
    bad_bytes.extend_from_slice(b"/data-\xff");
    let bad_data = PathBuf::from(OsString::from_vec(bad_bytes));
    let cache = temp.path().join("cache");
    let local = temp.path().join("local");
    let photo = temp.path().join("chart.dng");
    std::fs::copy(chart_path(), &photo)?;

    let out = cli(&bad_data, &cache, &local)
        .args(["inspect", "--json", photo.to_str().unwrap()])
        .output()?;
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "expected empty stderr in --json mode, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let dirs = doc["profile_dirs"].as_array().expect("profile_dirs array");
    assert!(
        dirs.iter()
            .filter_map(|v| v.as_str())
            .any(|s| s.contains("data-\u{FFFD}")),
        "expected lossy non-UTF-8 data dir in profile_dirs, got: {dirs:?}"
    );
    Ok(())
}
