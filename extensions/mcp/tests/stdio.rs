//! Exercise the shipped program over real stdio, with a synthetic desktop
//! socket. The app's own tests run it through `rawmakase mcp` against a real
//! editor (`app::shell::automation::mcp_tests`).
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

struct Client {
    child: Child,
    stdin: ChildStdin,
    replies: mpsc::Receiver<Value>,
    id: u64,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Client {
    fn start(dir: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rawmakase-mcp"))
            .arg("--data-dir")
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let value = serde_json::from_str(&line.unwrap())
                    .expect("stdout must contain only MCP JSON");
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            stdin,
            replies,
            id: 0,
        };
        let reply = client.request("initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
        assert_eq!(reply["result"]["serverInfo"]["name"], "rawmakase");
        assert_eq!(
            reply["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        writeln!(
            client.stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        client
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params})
        )
        .unwrap();
        loop {
            let value = self
                .replies
                .recv_timeout(Duration::from_secs(15))
                .expect("MCP did not reply");
            if value["id"] == self.id {
                return value;
            }
        }
    }
    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
    }
}

#[test]
fn stdio_discovery_and_missing_app_return_useful_results() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start(dir.path());
    let reply = client.request("tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().unwrap();
    for name in [
        "get_state",
        "get_capabilities",
        "find_photos",
        "set_photo_metadata",
        "open_photo",
        "set_parameter",
        "set_parameters",
        "set_tone_curve",
        "apply_curve_preset",
        "list_presets",
        "apply_preset",
        "list_profiles",
        "set_profile",
        "auto_tone",
        "auto_white_balance",
        "run_action",
        "save_photo",
        "preview_photo",
        "measure_photo",
        "export_photo",
        "get_job",
        "create_mask",
        "add_mask_component",
        "invert_mask",
        "delete_mask",
    ] {
        assert!(tools.iter().any(|t| t["name"] == name), "missing {name}");
    }
    let set = tools.iter().find(|t| t["name"] == "set_parameter").unwrap();
    assert!(
        set["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("target"))
    );
    let missing = client.tool("get_state", json!({}));
    assert_eq!(missing["result"]["isError"], true);
    assert_eq!(
        missing["result"]["structuredContent"]["code"],
        "app_unavailable"
    );
    let invalid = client.tool("set_parameter", json!({"param":"exposure","value":1}));
    assert!(invalid.get("error").is_some() || invalid["result"]["isError"] == true);
    assert!(client.tool("nonexistent", json!({})).get("error").is_some());
    assert!(client.request("ping", json!({})).get("result").is_some());
}

struct Desktop {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    requests: Arc<Mutex<Vec<Value>>>,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let joined = self.thread.take().unwrap().join();
        if !std::thread::panicking() {
            joined.unwrap();
        }
    }
}
impl Desktop {
    fn start(dir: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        std::fs::write(dir.join("control.json"), json!({"protocol":1,"port":listener.local_addr().unwrap().port(),"token":"synthetic-test-token"}).to_string()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (end, seen) = (stop.clone(), requests.clone());
        let thread = std::thread::spawn(move || {
            let mut preview = None;
            let mut loading = false;
            // Photo 18 can't be opened.
            let mut failed = false;
            while !end.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["token"], "synthetic-test-token");
                // Every request names the adapter, so the app can refuse it
                // while the extension is disabled.
                assert_eq!(request["adapter"], rawmakase_mcp::ADAPTER);
                seen.lock().unwrap().push(request.clone());
                let stale = request.get("target").is_some_and(|t| t["revision"] != 7);
                let mut state = json!({"mode":"develop","photo_id":17,"generation":3,"revision":7,"loaded":true,"values":{"exposure":0.5}});
                if request["cmd"] == "state" && failed {
                    state["photo_id"] = Value::Null;
                    state["loaded"] = false.into();
                    state["open_failed"] = 18.into();
                    state["message"] = "Previews built".into();
                    state["open_error"] = "Could not read the AVIF file".into();
                }
                if request["cmd"] == "state" && loading {
                    state["photo_id"] = Value::Null;
                    state["loaded"] = false.into();
                    loading = false;
                }
                let mut reply = json!({"ok":!stale,"protocol":1,"request_id":request["request_id"],"state":state,"result":null});
                if stale {
                    reply["code"] = "stale_target".into();
                    reply["error"] = "Edit changed".into();
                } else {
                    match request["cmd"].as_str().unwrap() {
                        "preview" => {
                            let path = request["path"].as_str().unwrap();
                            image::RgbImage::from_pixel(2, 2, image::Rgb([100u8, 80, 60]))
                                .save(path)
                                .unwrap();
                            preview = Some(path.to_owned());
                            reply["result"] = json!({"job_id":1,"status":"running","revision":7});
                        }
                        "measure" => {
                            reply["result"] =
                                json!({"job_id":2,"status":"running","generation":3,"revision":7});
                        }
                        "job" if request["job_id"] == 2 => {
                            reply["result"] = json!({
                                "job_id": 2,
                                "status": "completed",
                                "generation": 3,
                                "revision": 7,
                                "progress": 1.0,
                                "measurement": {
                                    "color_space": "srgb",
                                    "source": "preview",
                                    "width": 1600,
                                    "height": 1067,
                                    "full_width": 6000,
                                    "full_height": 4000,
                                    "valid_pixels": 1707200,
                                    "clipping": {
                                        "shadows_percent": 0.0,
                                        "highlights_percent": 0.5,
                                        "shadows_channels_percent": [0.0, 0.0, 0.0],
                                        "highlights_channels_percent": [0.5, 0.1, 0.0]
                                    },
                                    "regions": [{
                                        "label": "shirt",
                                        "x": 0.4,
                                        "y": 0.6,
                                        "width": 0.1,
                                        "height": 0.1,
                                        "pixels": 17072,
                                        "mean": [0.83, 0.85, 0.87],
                                        "median": [0.83, 0.85, 0.87],
                                        "mean_255": [211.65, 216.75, 221.85],
                                        "median_255": [211.65, 216.75, 221.85],
                                        "luma_mean": 0.847,
                                        "luma_median": 0.847,
                                        "clipping": {
                                            "shadows_percent": 0.0,
                                            "highlights_percent": 0.0,
                                            "shadows_channels_percent": [0.0, 0.0, 0.0],
                                            "highlights_channels_percent": [0.0, 0.0, 0.0]
                                        }
                                    }]
                                }
                            });
                        }
                        "job" => {
                            reply["result"] =
                                json!({"job_id":1,"status":"completed","revision":7,"path":preview})
                        }
                        "open" if request["id"] == 18 => {
                            failed = true;
                            reply["result"] = json!({"opened":{"id":18}});
                        }
                        "open" => {
                            loading = true;
                            reply["result"] = json!({"opened":{"id":17}});
                        }
                        "create_mask" if request["kind"] == "background" => {
                            reply["result"] = json!({"selection_id":1,"status":"running"});
                        }
                        "create_mask" if request["kind"] == "sky" => {
                            reply["result"] = json!({"selection_id":2,"status":"running"});
                        }
                        "create_mask" if request["kind"] == "subject" => {
                            reply["result"] = json!({"selection_id":3,"status":"running"});
                        }
                        "create_mask" => {
                            reply["result"] = json!({"mask":0,"component":0,"status":"completed"});
                        }
                        "add_mask_component" => {
                            reply["result"] = json!({"mask":0,"component":1,"status":"completed"});
                        }
                        "invert_mask" => {
                            reply["result"] = json!({"mask":0,"status":"completed"});
                        }
                        "delete_mask" => {
                            reply["result"] = json!({"mask":0,"status":"completed"});
                        }
                        "selection" if request["selection_id"] == 1 => {
                            reply["state"]["revision"] = 8.into();
                            reply["result"] = json!({
                                "selection_id":1,
                                "status":"completed",
                                "mask":0,
                                "component":0,
                                "generation":3,
                                "revision":8
                            });
                        }
                        "selection" if request["selection_id"] == 3 => {
                            reply["state"]["generation"] = 4.into();
                            reply["state"]["revision"] = 0.into();
                            reply["result"] = json!({
                                "selection_id":3,
                                "status":"completed",
                                "mask":0,
                                "component":0,
                                "generation":3,
                                "revision":8
                            });
                        }
                        "selection" if request["selection_id"] == 2 => {
                            reply["result"] = json!({
                                "selection_id":2,
                                "status":"failed",
                                "code":"needs_setup",
                                "error":"Install the Sky model in RAWmakase before using this mask"
                            });
                        }
                        _ => {}
                    }
                }
                writeln!(stream, "{reply}").unwrap();
            }
        });
        Self {
            stop,
            thread: Some(thread),
            requests,
        }
    }
}

#[test]
fn tools_forward_guards_preserve_errors_and_return_preview_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut client = Client::start(dir.path());
    let target = json!({"photo_id":17,"generation":3,"revision":7});
    let set = client.tool(
        "set_parameter",
        json!({"param":"exposure","value":0.5,"target":target}),
    );
    assert_ne!(set["result"]["isError"], true);
    assert_eq!(set["result"]["structuredContent"]["state"]["revision"], 7);
    let batch = client.tool(
        "set_parameters",
        json!({"values":{"exposure":0.85,"contrast":5,"highlights":-65,"shadows":38},"target":target}),
    );
    assert_ne!(batch["result"]["isError"], true, "{batch}");
    assert_eq!(batch["result"]["structuredContent"]["state"]["revision"], 7);
    let mask_target = json!({"photo_id":17,"generation":3,"revision":7,"mask":0});
    let mask_batch = client.tool(
        "set_parameters",
        json!({"values":{"exposure":0.5,"temperature":35},"target":mask_target}),
    );
    assert_ne!(mask_batch["result"]["isError"], true, "{mask_batch}");
    let empty_batch = client.tool("set_parameters", json!({"values":{},"target":target}));
    assert_eq!(empty_batch["result"]["isError"], true, "{empty_batch}");
    assert_eq!(
        empty_batch["result"]["structuredContent"]["code"],
        "invalid_request"
    );
    let bad = client.tool(
        "set_parameter",
        json!({"param":"exposure","value":1,"target":{"generation":3,"revision":6}}),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert_eq!(bad["result"]["structuredContent"]["code"], "stale_target");
    let points = json!([[0, 0], [0.25, 0.2], [0.75, 0.8], [1, 1]]);
    let curve = client.tool(
        "set_tone_curve",
        json!({"channel":"rgb","points":points,"target":target}),
    );
    assert_ne!(curve["result"]["isError"], true, "{curve}");
    assert!(curve.get("error").is_none(), "{curve}");
    client.tool("auto_tone", json!({"target":target}));
    client.tool("auto_white_balance", json!({"target":target}));
    let listed_profiles = client.tool("list_profiles", json!({"group":"Fujifilm"}));
    assert_ne!(
        listed_profiles["result"]["isError"], true,
        "{listed_profiles}"
    );
    let set_profile = client.tool(
        "set_profile",
        json!({"name":"Classic Chrome","group":"Fujifilm","amount":75,"target":target}),
    );
    assert_ne!(set_profile["result"]["isError"], true, "{set_profile}");
    let bad_amount = client.tool(
        "set_profile",
        json!({"name":"Classic Chrome","amount":250,"target":target}),
    );
    assert_eq!(bad_amount["result"]["isError"], true);
    assert_eq!(
        bad_amount["result"]["structuredContent"]["code"],
        "invalid_request"
    );
    let opened = client.tool("open_photo", json!({"id":17}));
    assert_eq!(
        opened["result"]["structuredContent"]["state"]["loaded"],
        true
    );
    let reply = client.tool("preview_photo", json!({"target":target,"max_edge":100}));
    assert_ne!(reply["result"]["isError"], true, "{reply}");
    let content = reply["result"]["content"].as_array().unwrap();
    let image = content.iter().find(|c| c["type"] == "image").unwrap();
    assert_eq!(image["mimeType"], "image/jpeg");
    let pixels = STANDARD.decode(image["data"].as_str().unwrap()).unwrap();
    assert_eq!(image::load_from_memory(&pixels).unwrap().width(), 2);
    let path = reply["result"]["structuredContent"]["result"]["path"]
        .as_str()
        .unwrap();
    assert!(
        !Path::new(path).exists(),
        "preview temporary files must be cleaned up"
    );
    let measured = client.tool(
        "measure_photo",
        json!({
            "target": target,
            "color_space": "srgb",
            "regions": [{"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1}]
        }),
    );
    assert_ne!(measured["result"]["isError"], true, "{measured}");
    assert_eq!(
        measured["result"]["structuredContent"]["result"]["measurement"]["source"],
        "preview"
    );
    assert_eq!(
        measured["result"]["structuredContent"]["result"]["measurement"]["regions"][0]["label"],
        "shirt"
    );
    // Combining full: true and max_edge is refused before contacting the app.
    let bad_measure = client.tool(
        "measure_photo",
        json!({"target": target, "full": true, "max_edge": 800}),
    );
    assert_eq!(bad_measure["result"]["isError"], true, "{bad_measure}");
    assert_eq!(
        bad_measure["result"]["structuredContent"]["code"],
        "invalid_request"
    );
    // A photo that can't be opened fails at once, with the reason, rather than
    // after 30 s of waiting for it to load.
    let started = std::time::Instant::now();
    let failed = client.tool("open_photo", json!({"id":18}));
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(
        failed["result"]["structuredContent"]["code"], "open_failed",
        "{failed}"
    );
    assert_eq!(
        failed["result"]["structuredContent"]["error"], "Could not read the AVIF file",
        "{failed}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    let requests = desktop.requests.lock().unwrap();
    let batch_req = requests
        .iter()
        .find(|r| r["cmd"] == "set_parameters" && r["target"]["mask"].is_null())
        .unwrap();
    assert_eq!(batch_req["target"]["revision"], 7);
    assert_eq!(batch_req["values"]["contrast"], 5.0);
    assert_eq!(batch_req["values"]["highlights"], -65.0);
    let mask_batch_req = requests
        .iter()
        .find(|r| r["cmd"] == "set_parameters" && r["target"]["mask"] == 0)
        .unwrap();
    assert_eq!(mask_batch_req["values"]["exposure"], 0.5);
    assert_eq!(mask_batch_req["values"]["temperature"], 35.0);
    let curve = requests.iter().find(|r| r["cmd"] == "curve").unwrap();
    assert_eq!(curve["target"]["revision"], 7);
    assert_eq!(
        serde_json::from_value::<Vec<[f32; 2]>>(curve["points"].clone()).unwrap(),
        serde_json::from_value::<Vec<[f32; 2]>>(points).unwrap()
    );
    assert!(requests.iter().any(|r| r["action"] == "auto_tone"));
    assert!(requests.iter().any(|r| r["action"] == "auto_white_balance"));
    let profiles_req = requests.iter().find(|r| r["cmd"] == "profiles").unwrap();
    assert_eq!(profiles_req["group"], "Fujifilm");
    let profile_req = requests.iter().find(|r| r["cmd"] == "profile").unwrap();
    assert_eq!(profile_req["name"], "Classic Chrome");
    assert_eq!(profile_req["group"], "Fujifilm");
    assert_eq!(profile_req["amount"], 75.0);
    assert_eq!(profile_req["target"]["revision"], 7);
    let measure_req = requests.iter().find(|r| r["cmd"] == "measure").unwrap();
    assert_eq!(measure_req["target"]["photo_id"], 17);
    assert_eq!(measure_req["target"]["generation"], 3);
    assert_eq!(measure_req["target"]["revision"], 7);
    assert_eq!(measure_req["color_space"], "srgb");
    assert_eq!(
        measure_req["regions"],
        json!([{"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1}])
    );
    // A failed mutation was sent once; the adapter never retries it.
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["target"]["revision"] == 6)
            .count(),
        1
    );
}

#[test]
fn mask_tools_create_combine_invert_delete_and_wait_for_ai_selections() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = Desktop::start(dir.path());
    let mut client = Client::start(dir.path());
    let target = json!({"photo_id":17,"generation":3,"revision":7});
    let mask_target = json!({"photo_id":17,"generation":3,"revision":7,"mask":0});

    // Synchronous gradient creation returns immediately.
    let linear = client.tool(
        "create_mask",
        json!({"kind":"linear","from":[0.5,0.0],"to":[0.5,0.5],"target":target}),
    );
    assert_ne!(linear["result"]["isError"], true, "{linear}");
    assert_eq!(linear["result"]["structuredContent"]["result"]["mask"], 0);

    // Asynchronous AI selection waits via wait + selection and returns completion.
    let bg = client.tool("create_mask", json!({"kind":"background","target":target}));
    assert_ne!(bg["result"]["isError"], true, "{bg}");
    assert_eq!(
        bg["result"]["structuredContent"]["result"]["status"],
        "completed"
    );
    assert_eq!(bg["result"]["structuredContent"]["result"]["mask"], 0);
    assert_eq!(bg["result"]["structuredContent"]["result"]["revision"], 8);

    // Failed AI selection surfaces structured error code and message.
    let sky = client.tool("create_mask", json!({"kind":"sky","target":target}));
    assert_eq!(sky["result"]["isError"], true, "{sky}");
    assert_eq!(sky["result"]["structuredContent"]["code"], "needs_setup");

    // Stale AI selection completion (photo or edit moved on before polling) is rejected.
    let stale_ai = client.tool("create_mask", json!({"kind":"subject","target":target}));
    assert_eq!(stale_ai["result"]["isError"], true, "{stale_ai}");
    assert_eq!(
        stale_ai["result"]["structuredContent"]["code"],
        "stale_target"
    );
    assert_eq!(
        stale_ai["result"]["structuredContent"]["state"]["generation"],
        4
    );
    assert_eq!(
        stale_ai["result"]["structuredContent"]["result"]["generation"],
        3
    );

    // Combine, invert, delete require target.mask.
    let missing_mask = client.tool("invert_mask", json!({"target":target}));
    assert_eq!(missing_mask["result"]["isError"], true);
    assert_eq!(
        missing_mask["result"]["structuredContent"]["code"],
        "target_required"
    );

    // create_mask rejects target.mask.
    let bad_scope = client.tool(
        "create_mask",
        json!({"kind":"background","target":mask_target}),
    );
    assert_eq!(bad_scope["result"]["isError"], true);
    assert_eq!(
        bad_scope["result"]["structuredContent"]["code"],
        "unsupported_scope"
    );

    let add = client.tool(
        "add_mask_component",
        json!({"op":"subtract","kind":"luminance_range","low":0.5,"high":1.0,"target":mask_target}),
    );
    assert_ne!(add["result"]["isError"], true, "{add}");
    assert_eq!(add["result"]["structuredContent"]["result"]["component"], 1);

    // entire_image takes no shape parameters, and refuses another kind's.
    let entire = client.tool(
        "add_mask_component",
        json!({"op":"intersect","kind":"entire_image","target":mask_target}),
    );
    assert_ne!(entire["result"]["isError"], true, "{entire}");
    let mixed = client.tool(
        "add_mask_component",
        json!({"op":"add","kind":"entire_image","low":0.5,"target":mask_target}),
    );
    assert_eq!(
        mixed["result"]["structuredContent"]["code"],
        "invalid_request"
    );

    let inv = client.tool("invert_mask", json!({"target":mask_target}));
    assert_ne!(inv["result"]["isError"], true, "{inv}");

    let del = client.tool("delete_mask", json!({"component":1,"target":mask_target}));
    assert_ne!(del["result"]["isError"], true, "{del}");

    let requests = desktop.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|r| r["cmd"] == "wait" && r["until"] == "selection" && r["selection_id"] == 1)
    );
    assert!(
        requests
            .iter()
            .any(|r| r["cmd"] == "selection" && r["selection_id"] == 1)
    );
    assert!(
        requests
            .iter()
            .any(|r| r["cmd"] == "add_mask_component" && r["op"] == "subtract")
    );
    assert!(
        requests
            .iter()
            .any(|r| r["cmd"] == "invert_mask" && r["target"]["mask"] == 0)
    );
    assert!(
        requests
            .iter()
            .any(|r| r["cmd"] == "delete_mask" && r["component"] == 1)
    );
}
