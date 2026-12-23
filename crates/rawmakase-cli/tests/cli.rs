//! End-to-end tests of the standalone `rawmakase-cli` binary across its
//! file-only subcommands.
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rawmakase-cli")
}

fn chart_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/charts/synthetic-d65.dng")
}

fn lensfun_archive() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lensfun/good.tar.bz2")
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
    // resolved `WhiteBalance="Auto"` Temperature/Tint (must be preserved). Its first
    // spot needs AI: each command leaves it out, says so and keeps the rest.
    let left_out = "Spot 1: heal_patchmatch spots need AI (not supported)";
    let sidecar_body = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                crs:Version="15.4" crs:ProcessVersion="15.4"
                crs:CameraProfile="Adobe Standard"
                crs:WhiteBalance="Auto" crs:Temperature="6350" crs:Tint="+10"
                crs:Exposure2012="+0.50" crs:HasSettings="True">
                <crs:Preset><rdf:Description crs:Name="Provenance"/></crs:Preset>
                <crs:RetouchAreas><rdf:Seq>
                    <rdf:li><rdf:Description crs:SpotType="heal_patchmatch" crs:SourceX="0.7" crs:OffsetY="0.6">
                        <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.3" crs:Y="0.3" crs:SizeX="0.05" crs:SizeY="0.05"/></rdf:Seq></crs:Masks>
                    </rdf:Description></rdf:li>
                    <rdf:li><rdf:Description crs:SpotType="clone" crs:SourceX="0.7" crs:OffsetY="0.6">
                        <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.3" crs:Y="0.3" crs:SizeX="0.05" crs:SizeY="0.05"/></rdf:Seq></crs:Masks>
                    </rdf:Description></rdf:li>
                </rdf:Seq></crs:RetouchAreas>
                <crs:MaskGroupBasedCorrections><rdf:Seq>
                    <rdf:li><rdf:Description crs:What="Correction" crs:LocalExposure2012="-0.5">
                        <crs:CorrectionMasks><rdf:Seq><rdf:li crs:What="Mask/Gradient" crs:MaskBlendMode="0" crs:ZeroX="0.5" crs:ZeroY="0.5" crs:FullX="0.5" crs:FullY="0.1"/></rdf:Seq></crs:CorrectionMasks>
                    </rdf:Description></rdf:li>
                </rdf:Seq></crs:MaskGroupBasedCorrections>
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
    // A saved recipe holds the masks but no spots.
    assert_eq!(saved["masks"].as_array().map(Vec::len), Some(1), "{saved}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains(left_out), "{said}");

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
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains(left_out), "{said}");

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
    assert_eq!(report["rendered"]["notices"][0], left_out, "{report}");
    assert!(out_dir.join("worker.tif").is_file());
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
