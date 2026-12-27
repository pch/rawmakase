use super::*;
use crate::captured_job::{ExecutionHook, JobStatus};
use rawmakase_decode::camera_look::cache::FitCache;
use rawmakase_engine::develop::ExportBackend;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

fn chart() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng")
}

struct Fixture {
    dir: tempfile::TempDir,
    server: JobServer,
}

impl Fixture {
    fn output(&self) -> std::path::PathBuf {
        self.dir.path().join("out")
    }
}

/// A server over a temporary input root holding `chart.dng` and an output
/// root, rendering on the CPU with `hook` run before each render.
fn fixture(
    hook: Option<ExecutionHook>,
    max_queue: usize,
    workers: usize,
    memory_mib: u64,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in");
    let output = dir.path().join("out");
    let staging = dir.path().join("staging");
    std::fs::create_dir_all(&input).unwrap();
    std::fs::create_dir_all(&output).unwrap();
    std::fs::copy(chart(), input.join("chart.dng")).unwrap();
    let memory = MemoryLimiter::new(memory_mib << 20, max_queue);
    let s3 = Arc::new(S3ProfileRegistry::default());
    let server = JobServer::new(ServerConfig {
        input_roots: AllowedRoots::from_dirs(std::slice::from_ref(&input)).unwrap(),
        output_roots: AllowedRoots::from_dirs(std::slice::from_ref(&output)).unwrap(),
        s3: Arc::clone(&s3),
        assets: Arc::new(AssetSnapshot::empty()),
        build: BuildIdentity {
            version: "test".into(),
            build_id: "test".into(),
            gpu: false,
        },
        staging_dir: staging.clone(),
        ai_denoise_model: None,
        ai_denoise_provider: Provider::default(),
        ai_upscale_model: None,
        ai_upscale_provider: Provider::default(),
        memory: memory.clone(),
        max_queue,
        workers,
        env: ExecutionEnv {
            memory,
            backend: Arc::new(ExportBackend::cpu_only()),
            s3,
            staging_dir: staging,
            decode_cache: None,
            fit_cache: FitCache::none(),
            ai_denoise: None,
            ai_upscale: None,
            max_s3_source_bytes: 1 << 20,
            before_render_hook: hook,
        },
    });
    Fixture { dir, server }
}

fn job(id: &str, output: &str) -> String {
    serde_json::json!({
        "id": id,
        "source": {"kind": "local", "path": "chart.dng"},
        "destination": {"kind": "local", "path": output},
        "max_edge": 64,
    })
    .to_string()
}

/// A hook that tells `entered` it runs, then holds the job until `release`
/// sends or the job is cancelled; it records whether it saw the cancel.
fn holding_hook(
    entered: mpsc::Sender<()>,
    release: Arc<Mutex<mpsc::Receiver<()>>>,
    saw_cancel: Arc<AtomicBool>,
) -> ExecutionHook {
    Arc::new(move |_job, cancel| {
        let _ = entered.send(());
        let started = Instant::now();
        loop {
            if cancel.is_cancelled() {
                saw_cancel.store(true, Ordering::SeqCst);
                cancel.check("Cancelled")?;
            }
            // Not held while waiting: jobs sharing the receiver take turns.
            if release.lock().unwrap().try_recv().is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the held job was neither released nor cancelled"
            );
        }
    })
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn start_http(server: &JobServer) -> (std::net::SocketAddr, Arc<AtomicBool>) {
    start_http_with(server, http::HttpOptions::default())
}

fn start_http_with(
    server: &JobServer,
    options: http::HttpOptions,
) -> (std::net::SocketAddr, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = server.clone();
    let stop_thread = Arc::clone(&stop);
    std::thread::spawn(move || {
        http::serve(listener, &server, &options, &stop_thread).unwrap();
    });
    (addr, stop)
}

fn post(addr: std::net::SocketAddr, body: &str) -> TcpStream {
    post_with(
        addr,
        "Host: 127.0.0.1\r\nContent-Type: application/json\r\n",
        body,
    )
}

/// A job posted with `headers` (each line ending in CRLF) and its length.
fn post_with(addr: std::net::SocketAddr, headers: &str, body: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "POST /v1/jobs HTTP/1.1\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    stream
}

/// The status code and JSON body of the answer on `stream`.
fn answer(stream: TcpStream) -> (u16, serde_json::Value) {
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    let code = status.split(' ').nth(1).unwrap().parse().unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (code, serde_json::from_slice(&body).unwrap())
}

#[test]
fn http_renders_a_job_and_reports_render_and_publish_separately() {
    let f = fixture(None, 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let (code, report) = answer(post(addr, &job("one", "a/chart.jpg")));
    assert_eq!(code, 200, "{report}");
    assert_eq!(report["status"], "completed");
    assert_eq!(report["id"], "one");
    assert_eq!(report["rendered"]["completed"], true);
    assert_eq!(report["upload"]["status"], "local_written");
    assert!(f.output().join("a/chart.jpg").is_file());
    // The same request again is refused: outputs are never replaced unasked.
    let (code, report) = answer(post(addr, &job("two", "a/chart.jpg")));
    assert_eq!(code, 409, "{report}");
    assert_eq!(report["error_code"], "destination_conflict");
    stop.store(true, Ordering::SeqCst);
    assert_eq!(f.server.status().memory.used_bytes, 0);
}

#[test]
fn http_disconnect_cancels_the_running_job_and_frees_its_memory() {
    let (entered_tx, entered) = mpsc::channel();
    let (_release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let client = post(addr, &job("gone", "gone.jpg"));
    entered
        .recv_timeout(Duration::from_secs(30))
        .expect("the job started");
    assert!(
        f.server.status().memory.used_bytes > 0,
        "the job reserved memory"
    );
    let closed = Instant::now();
    drop(client);
    wait_until("the disconnect cancelled the job", || {
        saw_cancel.load(Ordering::SeqCst)
    });
    assert!(
        closed.elapsed() < Duration::from_secs(2),
        "cancelled {:?} after the disconnect",
        closed.elapsed()
    );
    wait_until("the job left the server", || {
        f.server.status().admitted == 0
    });
    let status = f.server.status();
    assert_eq!(status.memory.used_bytes, 0);
    assert_eq!(status.memory.active_jobs, 0);
    assert_eq!(status.running, 0);
    assert!(!f.output().join("gone.jpg").exists());
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_close_after_extra_bytes_still_cancels() {
    let (entered_tx, entered) = mpsc::channel();
    let (_release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let mut client = post(addr, &job("extra", "extra.jpg"));
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    // A trailing CRLF, as some clients send, then the client leaves.
    client.write_all(b"\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    drop(client);
    wait_until("the close after extra bytes cancelled the job", || {
        saw_cancel.load(Ordering::SeqCst)
    });
    wait_until("the job left the server", || {
        f.server.status().admitted == 0
    });
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_refuses_foreign_hosts_and_non_json_jobs_without_a_token() {
    let ran = Arc::new(AtomicBool::new(false));
    let ran_hook = Arc::clone(&ran);
    let hook: ExecutionHook = Arc::new(move |_, _| {
        ran_hook.store(true, Ordering::SeqCst);
        Ok(())
    });
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let body = job("x", "x.jpg");
    // A rebound name: a page's own host pointed at 127.0.0.1.
    let (code, _) = answer(post_with(
        addr,
        "Host: attacker.example:8484\r\nContent-Type: application/json\r\n",
        &body,
    ));
    assert_eq!(code, 403);
    // A cross-site "simple" request a browser sends without a preflight.
    let (code, _) = answer(post_with(
        addr,
        "Host: localhost:8484\r\nContent-Type: text/plain\r\n",
        &body,
    ));
    assert_eq!(code, 415);
    assert!(!ran.load(Ordering::SeqCst));
    // IPv6 loopback with a port is this computer.
    let (code, report) = answer(post_with(
        addr,
        "Host: [::1]:8484\r\nContent-Type: application/json; charset=utf-8\r\n",
        &body,
    ));
    assert_eq!(code, 200, "{report}");
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_checks_the_token_before_reading_the_body() {
    let f = fixture(None, 4, 1, 2048);
    let (addr, stop) = start_http_with(
        &f.server,
        http::HttpOptions {
            token: Some(Arc::from("sesame")),
        },
    );
    // A head promising a large body, and no body: refused at once.
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"POST /v1/jobs HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: 40000000\r\n\r\n")
        .unwrap();
    let started = Instant::now();
    let (code, _) = answer(stream);
    assert_eq!(code, 401);
    assert!(started.elapsed() < Duration::from_secs(5));
    // With the token, any Host is served.
    let (code, report) = answer(post_with(
        addr,
        "Host: render.internal\r\nAuthorization: Bearer sesame\r\nContent-Type: application/json\r\n",
        &job("ok", "ok.jpg"),
    ));
    assert_eq!(code, 200, "{report}");
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_answers_an_endless_header_line_431_without_holding_it() {
    let f = fixture(None, 1, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"GET /v1/health HTTP/1.1\r\nX-Pad: ")
        .unwrap();
    // Twice the head limit, no newline. The server answers once it has read
    // past the limit, and may close before the rest is written.
    let _ = stream.write_all(&vec![b'a'; 128 * 1024]);
    let (code, _) = answer(stream);
    assert_eq!(code, 431);
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_refuses_connections_beyond_the_cap() {
    // max_queue 1 allows 1 + SPARE_CONNECTIONS (16) open connections.
    let f = fixture(None, 1, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let idle: Vec<TcpStream> = (0..17).map(|_| TcpStream::connect(addr).unwrap()).collect();
    wait_until("one more connection is refused", || {
        let mut extra = TcpStream::connect(addr).unwrap();
        extra
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        // Sent with the connection, as HTTP clients do: the 503 must still
        // arrive rather than a reset.
        let _ = extra.write_all(b"GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let mut text = String::new();
        let _ = extra.read_to_string(&mut text);
        text.contains("too_many_connections")
    });
    drop(idle);
    // Once they close, a request is served again.
    wait_until("the cap freed up", || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let mut text = String::new();
        let _ = s.read_to_string(&mut text);
        text.starts_with("HTTP/1.1 200")
    });
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn http_client_that_stays_is_not_cancelled_by_the_watcher() {
    let (entered_tx, entered) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let client = post(addr, &job("stays", "stays.jpg"));
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    release_tx.send(()).unwrap();
    let (code, report) = answer(client);
    assert_eq!(code, 200, "{report}");
    assert!(!saw_cancel.load(Ordering::SeqCst));
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn drain_refuses_new_jobs_and_lets_running_ones_finish() {
    let (entered_tx, entered) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let client = post(addr, &job("running", "running.jpg"));
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let server = f.server.clone();
    let drain = std::thread::spawn(move || server.shutdown(Duration::from_secs(30)));
    wait_until("the drain began", || f.server.status().draining);
    let (code, report) = answer(post(addr, &job("late", "late.jpg")));
    assert_eq!(code, 503);
    assert_eq!(report["error_code"], "draining");
    release_tx.send(()).unwrap();
    let (code, report) = answer(client);
    assert_eq!(code, 200, "{report}");
    assert_eq!(drain.join().unwrap(), DrainOutcome::Drained);
    assert!(!saw_cancel.load(Ordering::SeqCst));
    assert!(f.output().join("running.jpg").is_file());
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn drain_deadline_cancels_jobs_still_running() {
    let (entered_tx, entered) = mpsc::channel();
    let (_release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let client = post(addr, &job("slow", "slow.jpg"));
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let started = Instant::now();
    assert_eq!(
        f.server.shutdown(Duration::from_millis(200)),
        DrainOutcome::Cancelled
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(saw_cancel.load(Ordering::SeqCst));
    let (code, report) = answer(client);
    assert_eq!(code, 499);
    assert_eq!(report["status"], "cancelled");
    assert_eq!(f.server.status().memory.used_bytes, 0);
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn a_full_queue_refuses_more_jobs() {
    let (entered_tx, entered) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::new(AtomicBool::new(false)),
    );
    let f = fixture(Some(hook), 1, 1, 2048);
    let (addr, stop) = start_http(&f.server);
    let client = post(addr, &job("first", "first.jpg"));
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let (code, report) = answer(post(addr, &job("second", "second.jpg")));
    assert_eq!(code, 503);
    assert_eq!(report["error_code"], "queue_full");
    release_tx.send(()).unwrap();
    assert_eq!(answer(client).0, 200);
    stop.store(true, Ordering::SeqCst);
}

#[test]
fn a_panicking_job_reports_failure_and_releases_everything() {
    let hook: ExecutionHook = Arc::new(|_, _| panic!("boom"));
    let f = fixture(Some(hook), 4, 1, 2048);
    let admission = f.server.admit(Some("p".into())).unwrap();
    let request: RenderRequest = serde_json::from_str(&job("p", "p.jpg")).unwrap();
    let report = admission.run(&request);
    assert_eq!(report.status, JobStatus::RenderFailed);
    assert_eq!(report.error_code.as_deref(), Some("render_failed"));
    drop(admission);
    let status = f.server.status();
    assert_eq!(status.memory.used_bytes, 0);
    assert_eq!(status.memory.active_jobs, 0);
    assert_eq!((status.running, status.admitted), (0, 0));
}

#[test]
fn a_job_larger_than_the_memory_limit_is_refused_before_it_is_queued() {
    let ran = Arc::new(AtomicBool::new(false));
    let ran_hook = Arc::clone(&ran);
    let hook: ExecutionHook = Arc::new(move |_, _| {
        ran_hook.store(true, Ordering::SeqCst);
        Ok(())
    });
    // 64 MiB: less than the fixed per-job overhead plus the chart's pixels.
    let f = fixture(Some(hook), 4, 1, 32);
    let admission = f.server.admit(None).unwrap();
    let request: RenderRequest = serde_json::from_str(&job("big", "big.jpg")).unwrap();
    let report = admission.run(&request);
    assert_eq!(report.status, JobStatus::Rejected);
    assert_eq!(report.error_code.as_deref(), Some("memory_limit_exceeded"));
    assert_eq!(report.http_status(), 507);
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn a_recipe_needing_uncarried_mask_pixels_is_refused_before_it_is_queued() {
    use rawmakase_model::model::masks::{BitmapMask, MaskComponent, MaskGroup, MaskShape};
    let ran = Arc::new(AtomicBool::new(false));
    let ran_hook = Arc::clone(&ran);
    let hook: ExecutionHook = Arc::new(move |_, _| {
        ran_hook.store(true, Ordering::SeqCst);
        Ok(())
    });
    let f = fixture(Some(hook), 4, 1, 2048);
    let recipe = rawmakase_model::model::recipe::Recipe {
        masks: vec![MaskGroup {
            name: "subject".into(),
            components: vec![MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                id: "0123".into(),
                width: 8,
                height: 8,
                sampling: rawmakase_model::model::masks::BITMAP_SAMPLING,
                source: None,
            }))],
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut request: serde_json::Value = serde_json::from_str(&job("mask", "mask.jpg")).unwrap();
    request["recipe"] = serde_json::json!({
        "inline": rawmakase_model::model::saved_format::to_text(&recipe)
    });
    let request: RenderRequest = serde_json::from_value(request).unwrap();
    let report = f.server.admit(None).unwrap().run(&request);
    assert_eq!(report.status, JobStatus::Rejected);
    assert_eq!(report.error_code.as_deref(), Some("uncarried_mask_assets"));
    assert_eq!(report.http_status(), 422);
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn unsafe_local_paths_are_refused_with_403() {
    let f = fixture(None, 4, 1, 2048);
    let outside = f.dir.path().join("secret.dng");
    std::fs::copy(chart(), &outside).unwrap();
    // A symlink inside the root pointing out of it, where one can be made.
    #[cfg(unix)]
    let symlinked = {
        std::os::unix::fs::symlink(&outside, f.dir.path().join("in/link.dng")).unwrap();
        Some(("link.dng".to_string(), "out.jpg".to_string()))
    };
    #[cfg(not(unix))]
    let symlinked = None;
    let requests = [
        ("../secret.dng".to_string(), "out.jpg".to_string()),
        (outside.display().to_string(), "out.jpg".to_string()),
        ("chart.dng".to_string(), "../escape.jpg".to_string()),
    ]
    .into_iter()
    .chain(symlinked);
    for (source, destination) in requests {
        let request: RenderRequest = serde_json::from_value(serde_json::json!({
            "source": {"kind": "local", "path": source},
            "destination": {"kind": "local", "path": destination},
        }))
        .unwrap();
        let report = f.server.admit(None).unwrap().run(&request);
        assert_eq!(
            report.error_code.as_deref(),
            Some("unsafe_path"),
            "{source} -> {destination}: {report:?}"
        );
        assert_eq!(report.http_status(), 403);
    }
}

#[test]
fn worker_mode_runs_json_lines_and_cancels_by_id() {
    let (entered_tx, entered) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let hook = holding_hook(
        entered_tx,
        Arc::new(Mutex::new(release)),
        Arc::clone(&saw_cancel),
    );
    let f = fixture(Some(hook), 4, 2, 2048);
    let (mut input_tx, input_rx) = pipe();
    let output = SharedBuffer::default();
    let server = f.server.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let out = output.clone();
    let worker = std::thread::spawn(move || {
        worker::run(BufReader::new(input_rx), out, &server, &stop_worker).unwrap();
    });
    writeln!(input_tx, "not json").unwrap();
    input_tx.write_all(b"\xff\xfe\n").unwrap();
    writeln!(input_tx, "{}", job("keep", "keep.jpg")).unwrap();
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    writeln!(input_tx, "{}", job("drop", "drop.jpg")).unwrap();
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    writeln!(input_tx, r#"{{"cancel": "drop"}}"#).unwrap();
    wait_until("the cancel line cancelled its job", || {
        saw_cancel.load(Ordering::SeqCst)
    });
    release_tx.send(()).unwrap();
    drop(input_tx);
    worker.join().unwrap();
    assert!(f.server.wait_idle(Instant::now() + Duration::from_secs(60)));
    let reports: Vec<serde_json::Value> = output
        .text()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(reports.len(), 4, "{reports:?}");
    let by_id = |id: &str| {
        reports
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no report for {id}: {reports:?}"))
    };
    assert_eq!(
        reports
            .iter()
            .filter(|r| r["error_code"] == "invalid_request")
            .count(),
        2
    );
    assert_eq!(by_id("keep")["status"], "completed");
    assert_eq!(by_id("drop")["status"], "cancelled");
    assert!(f.output().join("keep.jpg").is_file());
    assert!(!f.output().join("drop.jpg").exists());
}

#[test]
fn worker_mode_rejects_oversized_lines_without_unbounded_buffering() {
    let f = fixture(None, 4, 1, 2048);
    let (mut input_tx, input_rx) = pipe();
    let output = SharedBuffer::default();
    let server = f.server.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let out = output.clone();
    let valid = job("after", "after.jpg");
    let limit = valid.len() + 32;
    let worker = std::thread::spawn(move || {
        worker::run_with_limit(BufReader::new(input_rx), out, &server, &stop_worker, limit)
            .unwrap();
    });
    // Oversized line exceeding `limit` must be rejected cleanly and the
    // following valid line must still execute.
    writeln!(input_tx, "{}", "x".repeat(limit + 200)).unwrap();
    writeln!(input_tx, "{valid}").unwrap();
    drop(input_tx);
    worker.join().unwrap();
    assert!(f.server.wait_idle(Instant::now() + Duration::from_secs(60)));
    let reports: Vec<serde_json::Value> = output
        .text()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert_eq!(reports[0]["status"], "rejected");
    assert_eq!(reports[0]["error_code"], "invalid_request");
    assert_eq!(reports[1]["id"], "after");
    assert_eq!(reports[1]["status"], "completed");
    assert!(f.output().join("after.jpg").is_file());
}

/// A blocking in-memory pipe.
fn pipe() -> (PipeWriter, PipeReader) {
    let (tx, rx) = mpsc::channel();
    (
        PipeWriter(tx),
        PipeReader {
            rx,
            buffered: Vec::new(),
        },
    )
}

struct PipeWriter(mpsc::Sender<Vec<u8>>);

impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.send(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct PipeReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buffered: Vec<u8>,
}

impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.buffered.is_empty() {
            match self.rx.recv() {
                Ok(bytes) => self.buffered = bytes,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.buffered.len());
        buf[..n].copy_from_slice(&self.buffered[..n]);
        self.buffered.drain(..n);
        Ok(n)
    }
}

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
