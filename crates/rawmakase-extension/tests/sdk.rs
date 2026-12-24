//! The run loop against the mock host: the handshake, requests both ways,
//! cancellation, panels, adapters, mask generators, sources and export
//! destinations.
use rawmakase_extension::mock::{MockHost, Recorded};
use rawmakase_extension::protocol::buffer::{
    Access, Alpha, Buffer, Meaning, Primaries, Region, Sample, Space, Transfer, White,
};
use rawmakase_extension::protocol::controls::{Control, ControlKind};
use rawmakase_extension::protocol::message::NeedsSetup;
use rawmakase_extension::protocol::method::{
    AppEvent, AppRequest, CatalogFacts, CommandRun, DeviceState, Empty, EmptyMask, ExportBegin,
    ExportEnd, ExportEnded, ExportFile, ExportStopped, FileResult, Hello, MaskGenerate,
    MaskGenerated, Operation, RetouchGenerate, RetouchGenerated, Sent, SettingChanged,
    SettingsChange, SourceReport, SourceStarted, SourceStopped,
};
use rawmakase_extension::protocol::viewer::{Bounds, Click, MAX_CLICKS, ViewerInput};
use rawmakase_extension::{
    Context, ControlAdapter, Delivery, ErrorCode, Extension, Host, MaskAsk, MaskGenerator, Panel,
    RemoteError, RetouchAsk, RetouchGenerator, ServeOptions, Source, collected,
};
use serde_json::{Value, json};
use std::sync::mpsc;
use std::time::Duration;

fn toggle(value: bool, help: Option<&str>) -> Vec<Control> {
    vec![Control {
        id: Some("on".into()),
        label: Some("Listen".into()),
        help: help.map(str::to_string),
        visible_when: None,
        disabled: false,
        kind: ControlKind::Toggle { value },
    }]
}

struct Switch(bool);
impl Panel for Switch {
    fn open(&mut self, _cx: &Context) -> Result<Vec<Control>, RemoteError> {
        Ok(toggle(self.0, None))
    }
    fn changed(
        &mut self,
        _cx: &Context,
        control: &str,
        value: Value,
    ) -> Result<Vec<Control>, RemoteError> {
        match (control, value.as_bool()) {
            ("on", Some(on)) => {
                self.0 = on;
                Ok(toggle(on, None))
            }
            _ => Ok(toggle(self.0, Some("Not a switch value"))),
        }
    }
}

#[test]
fn a_session_says_hello_runs_commands_and_ends_on_quitting() {
    let extension = Extension::new()
        .command("echo", |_cx: &Context, run: CommandRun| Ok(run.input))
        .command("setting", |cx: &Context, _run: CommandRun| {
            Ok(cx.settings().get("speed").cloned().unwrap_or_default())
        })
        .panel("switch", Switch(false));
    let host = MockHost::start(extension);
    // Nothing before the handshake.
    let early = host.run_command("echo", None, json!(1)).unwrap_err();
    assert_eq!(early.code, ErrorCode::InvalidRequest);
    let hello = host.hello().unwrap();
    assert_eq!(hello.protocol, rawmakase_extension::protocol::PROTOCOL);
    assert_eq!(
        hello.implements,
        ["command/echo", "command/setting", "panel/switch"]
    );
    // API 1 hands the input over as it came, whatever it is.
    assert_eq!(
        host.run_command("echo", None, json!({"a": 1})).unwrap(),
        json!({"a": 1})
    );
    let unknown = host.run_command("nope", None, Value::Null).unwrap_err();
    assert_eq!(unknown.code, ErrorCode::InvalidRequest);
    let method = host
        .request(AppRequest::PanelOpen(
            rawmakase_extension::protocol::method::PanelOpen {
                panel: "none".into(),
            },
        ))
        .unwrap_err();
    assert_eq!(method.code, ErrorCode::InvalidRequest);
    // Settings changes reach the handlers.
    host.event(AppEvent::SettingChanged(SettingChanged {
        id: "speed".into(),
        value: json!(3),
    }));
    assert_eq!(
        host.run_command("setting", None, Value::Null).unwrap(),
        json!(3)
    );
    // Panels answer with their controls, and a bad value with its help.
    assert_eq!(host.open_panel("switch").unwrap(), toggle(false, None));
    assert_eq!(
        host.change("switch", "on", json!(true)).unwrap(),
        toggle(true, None)
    );
    let refused = host.change("switch", "on", json!("yes")).unwrap();
    assert_eq!(refused, toggle(true, Some("Not a switch value")));
    assert_eq!(
        host.click("switch", "on").unwrap_err().code,
        ErrorCode::InvalidRequest
    );
    host.finish().unwrap();
}

#[test]
fn another_protocol_ends_the_session() {
    let host = MockHost::start(Extension::new());
    let hello = Hello {
        protocol: 99,
        app_version: "9.0.0".into(),
        extension: "test.extension".into(),
        settings: Default::default(),
        contributions: vec![],
        data_dir: "data".into(),
        cache_dir: "cache".into(),
        session: 1,
    };
    let error = host.hello_with(hello).unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedProtocol);
    assert!(host.finish().is_err());
}

#[test]
fn a_command_proposes_through_the_host_and_sees_its_reply() {
    let extension = Extension::new().command("auto", |cx: &Context, run: CommandRun| {
        let snapshot = cx.host().read_selection()?;
        assert!(run.target.is_none());
        let changes = snapshot
            .photos
            .iter()
            .map(|p| SettingsChange {
                photo: p.id,
                settings: json!({"exposure": 0.5}).as_object().unwrap().clone(),
            })
            .collect();
        let proposed = cx
            .host()
            .propose_settings(cx.op(), snapshot.token, changes)?;
        cx.progress(Some(1.0), Some("done"));
        Ok(json!(proposed.applied))
    });
    let host = MockHost::start_with(extension, |method, params| match method {
        "read.selection" => Ok(json!({"token": "t1", "photos": [
            {"id": 4, "path": "/p/a.dng"}, {"id": 5, "path": "/p/b.dng"}]})),
        "propose.settings" => {
            assert_eq!(params["token"], "t1");
            Ok(json!({"applied": [4], "refused": [{"photo": 5, "code": "stale_target"}]}))
        }
        other => Err(RemoteError::new(ErrorCode::UnknownMethod, other)),
    });
    host.hello().unwrap();
    let id = host.send_request(AppRequest::CommandRun(CommandRun {
        command: "auto".into(),
        target: None,
        input: Value::Null,
    }));
    assert_eq!(host.wait(id).unwrap(), json!([4]));
    let recorded = host.recorded();
    let methods: Vec<_> = recorded
        .iter()
        .filter_map(|r| match r {
            Recorded::Request { method, params, .. } => Some((method.as_str(), params.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(methods[0].0, "read.selection");
    assert_eq!(methods[1].0, "propose.settings");
    // The proposal names the app's request it belongs to.
    assert_eq!(methods[1].1["op"], json!(id));
    assert!(
        recorded
            .iter()
            .any(|r| matches!(r, Recorded::Progress { id: i, .. } if *i == id))
    );
    host.finish().unwrap();
}

#[test]
fn a_cancelled_request_ends_cancelled_whether_it_ran_or_waited() {
    let (started_tx, started) = mpsc::channel();
    let extension = Extension::new().command("slow", move |cx: &Context, _run: CommandRun| {
        let _ = started_tx.send(());
        // The flag lent to work that polls its own is the same one.
        let flag = cx.cancel_flag();
        for _ in 0..1000 {
            if flag.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(cx.is_cancelled());
                return Err(RemoteError::new(ErrorCode::Cancelled, "stopped"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(json!("finished"))
    });
    let host = MockHost::start(extension);
    host.hello().unwrap();
    let run = || {
        host.send_request(AppRequest::CommandRun(CommandRun {
            command: "slow".into(),
            target: None,
            input: Value::Null,
        }))
    };
    let running = run();
    let waiting = run();
    started.recv_timeout(Duration::from_secs(10)).unwrap();
    // The second is cancelled while it waits behind the first, then the first
    // while it runs.
    host.cancel(waiting);
    host.cancel(running);
    assert_eq!(host.wait(running).unwrap_err().code, ErrorCode::Cancelled);
    assert_eq!(host.wait(waiting).unwrap_err().code, ErrorCode::Cancelled);
    // A cancel for a request already answered changes nothing.
    host.cancel(running);
    assert_eq!(
        host.run_command("missing", None, Value::Null)
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    host.finish().unwrap();
}

#[test]
fn api_2_checks_a_commands_viewer_input_before_its_handler_runs() {
    let (ran_tx, ran) = mpsc::channel();
    let extension = Extension::new().command("pick", move |_cx: &Context, run: CommandRun| {
        let _ = ran_tx.send(());
        let input = run.viewer_input()?;
        Ok(serde_json::to_value(input).unwrap())
    });
    let host =
        MockHost::start_with_options(extension, ServeOptions { api: 2 }, |_, _| Ok(Value::Null));
    host.hello().unwrap();
    let clicks = json!({"kind": "points", "clicks": [
        {"x": 0.25, "y": 0.5, "positive": true},
        {"x": 0.75, "y": 0.5, "positive": false}]});
    assert_eq!(
        host.run_command("pick", None, clicks.clone()).unwrap(),
        clicks
    );
    assert_eq!(
        host.run_command("pick", None, Value::Null).unwrap(),
        Value::Null
    );
    assert_eq!(ran.try_iter().count(), 2);
    let too_many = json!({"kind": "points", "clicks":
        vec![json!({"x": 0.5, "y": 0.5, "positive": true}); MAX_CLICKS + 1]});
    for bad in [
        json!({"a": 1}),
        json!({"kind": "brush"}),
        json!({"kind": "point", "x": 1.5, "y": 0.5}),
        json!({"kind": "box", "x0": 0.6, "y0": 0.1, "x1": 0.5, "y1": 0.9}),
        too_many,
    ] {
        let error = host.run_command("pick", None, bad.clone()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest, "{bad}");
    }
    assert_eq!(ran.try_iter().count(), 0, "refused before the handler ran");
    host.finish().unwrap();
    // API 1 hands it over as it came; the handler checks it if it asks.
    let (ran_tx, ran) = mpsc::channel();
    let extension = Extension::new().command("pick", move |_cx: &Context, run: CommandRun| {
        let _ = ran_tx.send(());
        run.viewer_input()
            .map(|input| serde_json::to_value(input).unwrap())
    });
    let host = MockHost::start(extension);
    host.hello().unwrap();
    let error = host
        .run_command("pick", None, json!({"kind": "brush"}))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(ran.try_iter().count(), 1, "the handler ran and refused it");
    host.finish().unwrap();
}

#[test]
fn a_reply_too_long_for_a_line_arrives_as_too_large() {
    let extension = Extension::new().command("big", |_cx: &Context, _run: CommandRun| {
        Ok(json!("x".repeat(rawmakase_extension::protocol::MAX_LINE)))
    });
    let host = MockHost::start(extension);
    host.hello().unwrap();
    let error = host.run_command("big", None, Value::Null).unwrap_err();
    assert_eq!(error.code, ErrorCode::TooLarge);
    host.finish().unwrap();
}

/// An adapter whose device connects, turns a dial, and disconnects, from a
/// thread of its own.
struct Dial(Option<std::thread::JoinHandle<()>>);
impl ControlAdapter for Dial {
    fn start(&mut self, host: Host) -> Result<(), RemoteError> {
        self.0 = Some(std::thread::spawn(move || {
            let epoch = 1;
            host.device("dial", "knob", DeviceState::Connected, epoch)
                .unwrap();
            let ops = vec![Operation::Adjust {
                param: "exposure".into(),
                ticks: 2,
            }];
            let operated = host.operate("dial", "knob", epoch, ops).unwrap();
            assert_eq!(operated.applied, 1);
            host.device("dial", "knob", DeviceState::Disconnected, epoch)
                .unwrap();
        }));
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

#[test]
fn an_adapter_starts_after_hello_and_reports_from_its_own_thread() {
    let host = MockHost::start_with(Extension::new().adapter("dial", Dial(None)), |method, _| {
        Ok(if method == "adapter.operate" {
            json!({"applied": 1})
        } else {
            Value::Null
        })
    });
    let hello = host.hello().unwrap();
    assert_eq!(hello.implements, ["control-adapter/dial"]);
    let recorded = host.wait_for(|r| r.len() >= 3);
    let methods: Vec<_> = recorded
        .iter()
        .map(|r| match r {
            Recorded::Request { method, params, .. } => (method.clone(), params["state"].clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        methods,
        [
            ("adapter.device".to_string(), json!("connected")),
            ("adapter.operate".to_string(), Value::Null),
            ("adapter.device".to_string(), json!("disconnected")),
        ]
    );
    // Events reach the handler, and quitting ends the session.
    host.event(AppEvent::SelectionChanged(Empty {}));
    host.finish().unwrap();
}

/// A source that reports one file from a thread of its own in each scope
/// started, and records what it was told.
struct Card {
    told: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Source for Card {
    fn start(&mut self, host: Host, started: SourceStarted) -> Result<(), RemoteError> {
        self.told
            .lock()
            .unwrap()
            .push(format!("start {} {}", started.scope, started.catalog));
        let told = self.told.clone();
        self.thread = Some(std::thread::spawn(move || {
            let folder = std::env::temp_dir();
            let reported = host.report(SourceReport {
                source: started.source,
                scope: started.scope,
                folder: folder.clone(),
                files: vec![folder.join("a.cr3")],
                show: true,
                negative: None,
            });
            told.lock()
                .unwrap()
                .push(format!("reported {:?}", reported.map(|r| r.added)));
        }));
        Ok(())
    }
    fn stop(&mut self, scope: u64) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.told.lock().unwrap().push(format!("stop {scope}"));
    }
}

#[test]
fn a_source_reports_in_its_scope_and_tries_again_while_the_app_is_busy() {
    let told = std::sync::Arc::default();
    let card = Card {
        told: std::sync::Arc::clone(&told),
        thread: None,
    };
    let mut busy = 2;
    let host = MockHost::start_with_options(
        Extension::new().source("card", card),
        ServeOptions { api: 3 },
        move |method, _| {
            assert_eq!(method, "source.report");
            if busy > 0 {
                busy -= 1;
                return Err(RemoteError::new(ErrorCode::Busy, "adding a folder"));
            }
            Ok(json!({"added": 1, "photos": [], "refused": []}))
        },
    );
    assert_eq!(host.hello().unwrap().implements, ["source/card"]);
    // A scope of another source, or one stopped that isn't running, is
    // nobody's.
    host.event(AppEvent::SourceStopped(SourceStopped {
        source: "card".into(),
        scope: 9,
    }));
    host.event(AppEvent::SourceStarted(SourceStarted {
        source: "card".into(),
        scope: 3,
        catalog: "Studio".into(),
    }));
    let recorded = host.wait_for(|r| r.len() >= 3);
    let reports: Vec<_> = recorded
        .iter()
        .map(|r| match r {
            Recorded::Request { method, params, .. } => {
                assert_eq!(method, "source.report");
                (params["scope"].clone(), params["show"].clone())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(reports, vec![(json!(3), json!(true)); 3]);
    // Another catalog: the scope running stops before the next starts.
    host.event(AppEvent::SourceStarted(SourceStarted {
        source: "card".into(),
        scope: 4,
        catalog: "Home".into(),
    }));
    host.wait_for(|r| r.len() >= 4);
    // The session ending stops the scope still running.
    host.finish().unwrap();
    assert_eq!(
        *told.lock().unwrap(),
        [
            "start 3 Studio",
            "reported Ok(1)",
            "stop 3",
            "start 4 Home",
            "reported Ok(1)",
            "stop 4"
        ]
    );
}

#[test]
fn a_request_to_a_host_that_went_away_fails_instead_of_waiting() {
    let (tx, rx) = mpsc::channel();
    let extension = Extension::new().on_event(move |event, host: &Host| {
        if matches!(event, AppEvent::CatalogClosed(_)) {
            let _ = tx.send(host.clone());
        }
    });
    let host = MockHost::start(extension);
    host.hello().unwrap();
    host.event(AppEvent::CatalogClosed(Empty {}));
    let program_host = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(program_host.session(), 1);
    host.finish().unwrap();
    // The program's reader sees the channel close soon after the session ends;
    // from then on every request fails at once.
    let closed = (0..500).any(|_| {
        let failed = program_host
            .request_timeout("read.selection", Value::Null, Duration::from_millis(10))
            .is_err_and(|e| e.code == ErrorCode::Exited);
        failed || {
            std::thread::sleep(Duration::from_millis(10));
            false
        }
    });
    assert!(closed);
}

/// `serve(reader, writer)` keeps phase 2's signature, so custom transports and
/// test harnesses written against it still compile.
#[test]
fn serve_keeps_its_signature() {
    let _: fn(Extension, std::io::Empty, std::io::Sink) -> std::io::Result<()> = Extension::serve;
    let _: fn(Extension, std::io::Empty, std::io::Sink, ServeOptions) -> std::io::Result<()> =
        Extension::serve_with_options;
}

#[test]
fn a_mode_the_sdk_does_not_serve_is_refused_before_reading() {
    for api in [0, rawmakase_extension::protocol::manifest::API + 1] {
        let error = Extension::new()
            .serve_with_options(std::io::empty(), std::io::sink(), ServeOptions { api })
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{api}");
    }
    assert_eq!(ServeOptions::default().api, 1);
}

/// The tests that map buffers take this lock: the SDK's count of mapped
/// buffers is the process's, and one of them checks it.
fn mapping() -> std::sync::MutexGuard<'static, ()> {
    static MAPPING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    MAPPING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A generator that records what it was asked, needs setup once, finds
/// nothing without input, and writes each pixel's red as its coverage.
struct Subject {
    installed: bool,
    asked: mpsc::Sender<MaskGenerate>,
}
impl MaskGenerator for Subject {
    fn generate(&mut self, _cx: &Context, ask: MaskAsk<'_>) -> Result<MaskGenerated, RemoteError> {
        if !self.installed {
            return Err(NeedsSetup {
                what: "the Subject model".into(),
                bytes: 184_000_000,
            }
            .error());
        }
        let (image, coverage) = (&ask.request.image, &ask.request.coverage);
        for y in 0..image.height as usize {
            for x in 0..image.width as usize {
                ask.coverage[y * coverage.stride as usize + x] =
                    ask.image[y * image.stride as usize + x * 3];
            }
        }
        let empty = ask.request.input.is_none().then_some(EmptyMask::NoSubject);
        let _ = self.asked.send(ask.request);
        Ok(MaskGenerated {
            model: "sam2.1-hiera-small@0123456789abcdef".into(),
            model_key: "sam2.1/v3".into(),
            empty,
            candidate: None,
            candidates: None,
        })
    }
    fn setup(&mut self, cx: &Context, generator: &str) -> Result<(), RemoteError> {
        assert_eq!(generator, "subject");
        cx.progress(Some(1.0), Some("Downloaded"));
        self.installed = true;
        Ok(())
    }
}

/// A 64x48 image whose red is `(x + y) % 256`.
fn image() -> Vec<u8> {
    (0..48usize)
        .flat_map(|y| (0..64usize).flat_map(move |x| [((x + y) % 256) as u8, 7, 9]))
        .collect()
}

/// The coverage [`Subject`] writes for [`image`].
fn expected_coverage() -> Vec<u8> {
    (0..48usize)
        .flat_map(|y| (0..64usize).map(move |x| ((x + y) % 256) as u8))
        .collect()
}

/// A mask request for a 64x48 image, as the app will send it.
fn mask_request(input: Option<ViewerInput>) -> MaskGenerate {
    let region = Region {
        space: Space::ImageFrame,
        rect: [0.0, 0.0, 1.0, 1.0],
        scale: 0.05,
        overlap: 0,
    };
    let image = Buffer {
        handle: 0,
        bytes: 64 * 48 * 3,
        width: 64,
        height: 48,
        stride: 64 * 3,
        channels: 3,
        sample: Sample::U8,
        meaning: Meaning::Color {
            primaries: Primaries::Srgb,
            white: White::D65,
            transfer: Transfer::Srgb,
            alpha: Alpha::None,
        },
        region,
        access: Access::Read,
    };
    let coverage = Buffer {
        handle: 1,
        bytes: 64 * 48,
        stride: 64,
        channels: 1,
        meaning: Meaning::Coverage,
        access: Access::Write,
        ..image
    };
    MaskGenerate {
        generator: "subject".into(),
        input,
        image,
        coverage,
        image_key: "0123456789abcdef".into(),
        candidate: None,
        edge: None,
    }
}

#[test]
fn a_mask_generator_sets_up_then_generates_from_checked_requests() {
    let _mapping = mapping();
    let (asked, requests) = mpsc::channel();
    let extension = Extension::new().mask_generator(
        "subject",
        Subject {
            installed: false,
            asked,
        },
    );
    let host =
        MockHost::start_with_options(extension, ServeOptions { api: 2 }, |_, _| Ok(Value::Null));
    let hello = host.hello().unwrap();
    assert_eq!(hello.implements, ["mask-generator/subject"]);
    let prompt = ViewerInput::Prompt {
        clicks: vec![Click {
            x: 0.25,
            y: 0.5,
            positive: true,
        }],
        bounds: Some(Bounds {
            x0: 0.1,
            y0: 0.1,
            x1: 0.9,
            y1: 0.9,
        }),
    };
    // Not installed: the setup it needs travels as the error's message.
    let needs = host
        .generate_mask(mask_request(Some(prompt.clone())), &image())
        .unwrap_err();
    assert_eq!(needs.code, ErrorCode::NeedsSetup);
    let setup = NeedsSetup::read(&needs.message).unwrap();
    assert_eq!(setup.bytes, 184_000_000);
    host.setup_mask("subject").unwrap();
    assert!(
        host.recorded()
            .iter()
            .any(|r| matches!(r, Recorded::Progress { done: Some(d), .. } if *d == 1.0))
    );
    // Installed: the request reaches the handler whole, descriptors as sent,
    // with the image's pixels, and the coverage it writes comes back.
    let (result, coverage) = host
        .generate_mask(mask_request(Some(prompt.clone())), &image())
        .unwrap();
    assert_eq!(coverage, expected_coverage());
    assert_eq!(rawmakase_extension::mapped_buffers(), 0);
    assert_eq!(result.empty, None);
    assert_eq!(result.model_key, "sam2.1/v3");
    assert_eq!(
        requests.recv_timeout(Duration::from_secs(10)).unwrap(),
        mask_request(Some(prompt))
    );
    let (automatic, _) = host.generate_mask(mask_request(None), &image()).unwrap();
    assert_eq!(automatic.empty, Some(EmptyMask::NoSubject));
    requests.recv_timeout(Duration::from_secs(10)).unwrap();
    // A request that doesn't validate never reaches the handler.
    let outside = mask_request(Some(ViewerInput::Point { x: 1.5, y: 0.5 }));
    let mut short = mask_request(None);
    short.coverage.bytes = 10;
    for request in [outside, short] {
        assert_eq!(
            host.generate_mask(request, &image()).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
    }
    assert!(requests.try_recv().is_err());
    // Generators it doesn't implement.
    let mut sky = mask_request(None);
    sky.generator = "sky".into();
    assert_eq!(
        host.generate_mask(sky, &image()).unwrap_err().code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        host.setup_mask("sky").unwrap_err().code,
        ErrorCode::InvalidRequest
    );
    host.finish().unwrap();
}

#[test]
fn the_mock_refuses_a_mask_result_the_app_would_refuse() {
    let _mapping = mapping();
    let extension = Extension::new().mask_generator("subject", LongModel);
    let host =
        MockHost::start_with_options(extension, ServeOptions { api: 2 }, |_, _| Ok(Value::Null));
    host.hello().unwrap();
    let error = host
        .generate_mask(mask_request(None), &image())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("model"), "{error}");
    host.finish().unwrap();
}

#[test]
fn an_api_1_mock_passes_no_handles() {
    let host = MockHost::start(Extension::new().mask_generator("subject", LongModel));
    host.hello().unwrap();
    let error = host
        .generate_mask(mask_request(None), &image())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("API 1"), "{error}");
    host.finish().unwrap();
}

struct LongModel;
impl MaskGenerator for LongModel {
    fn generate(&mut self, _cx: &Context, _: MaskAsk<'_>) -> Result<MaskGenerated, RemoteError> {
        Ok(MaskGenerated {
            model: "m".repeat(129),
            model_key: "k".into(),
            empty: None,
            candidate: None,
            candidates: None,
        })
    }
}

/// Requests a [`Buffer`] can describe but the mask contract doesn't take: each
/// buffer is valid on its own, so only the mask shape refuses them.
fn off_contract() -> Vec<(&'static str, MaskGenerate)> {
    let base = || mask_request(None);
    let with = |name, change: &dyn Fn(&mut MaskGenerate)| {
        let mut request = base();
        change(&mut request);
        request.image.validate().unwrap();
        request.coverage.validate().unwrap();
        (name, request)
    };
    let color = |primaries, white, transfer, alpha| Meaning::Color {
        primaries,
        white,
        transfer,
        alpha,
    };
    vec![
        with("u16 image", &|r| {
            r.image.sample = Sample::U16;
            r.image.stride = 64 * 3 * 2;
            r.image.bytes = 64 * 3 * 2 * 48;
        }),
        with("rgba image", &|r| {
            r.image.channels = 4;
            r.image.meaning = color(Primaries::Srgb, White::D65, Transfer::Srgb, Alpha::Straight);
            r.image.stride = 64 * 4;
            r.image.bytes = 64 * 4 * 48;
        }),
        with("linear image", &|r| {
            r.image.meaning = color(Primaries::Srgb, White::D65, Transfer::Linear, Alpha::None);
        }),
        with("camera primaries", &|r| {
            r.image.meaning = color(
                Primaries::Camera,
                White::Camera,
                Transfer::Linear,
                Alpha::None,
            );
        }),
        with("f32 coverage", &|r| {
            r.coverage.sample = Sample::F32;
            r.coverage.stride = 64 * 4;
            r.coverage.bytes = 64 * 4 * 48;
        }),
        with("output space", &|r| {
            r.image.region.space = Space::Output;
            r.coverage.region.space = Space::Output;
        }),
        with("partial rect", &|r| {
            r.image.region.rect = [0.0, 0.0, 0.5, 1.0];
            r.coverage.region.rect = [0.0, 0.0, 0.5, 1.0];
        }),
        with("overlap", &|r| {
            r.image.region.overlap = 1;
            r.coverage.region.overlap = 1;
        }),
    ]
}

#[test]
fn a_request_off_the_mask_contract_never_reaches_the_handler() {
    let _mapping = mapping();
    let (asked, requests) = mpsc::channel();
    let extension = Extension::new().mask_generator(
        "subject",
        Subject {
            installed: true,
            asked,
        },
    );
    let host =
        MockHost::start_with_options(extension, ServeOptions { api: 2 }, |_, _| Ok(Value::Null));
    host.hello().unwrap();
    for (name, request) in off_contract() {
        let error = host.generate_mask(request, &image()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest, "{name}");
    }
    assert!(requests.try_recv().is_err());
    // The contract's own shape still gets through.
    host.generate_mask(mask_request(None), &image()).unwrap();
    requests.recv_timeout(Duration::from_secs(10)).unwrap();
    host.finish().unwrap();
}

/// A retouch generator that fills the painted pixels with the mean of the
/// unpainted ones, and refuses when the settings say so.
struct Fill;
impl RetouchGenerator for Fill {
    fn generate(
        &mut self,
        cx: &Context,
        ask: RetouchAsk<'_>,
    ) -> Result<RetouchGenerated, RemoteError> {
        if cx.settings().get("key").and_then(Value::as_str) == Some("") {
            return Err(RemoteError::new(ErrorCode::NeedsSetup, "Set an API key"));
        }
        let (image, coverage) = (&ask.request.image, &ask.request.coverage);
        let (w, h) = (image.width as usize, image.height as usize);
        let (mut sum, mut n) = ([0u64; 3], 0u64);
        for y in 0..h {
            for x in 0..w {
                if ask.coverage[y * coverage.stride as usize + x] == 0 {
                    let pixel = &ask.image[y * image.stride as usize + x * 3..][..3];
                    for (total, v) in sum.iter_mut().zip(pixel) {
                        *total += u64::from(*v);
                    }
                    n += 1;
                }
            }
        }
        let mean = sum.map(|s| (s / n.max(1)) as u8);
        for y in 0..h {
            for x in 0..w {
                let i = y * ask.request.result.stride as usize + x * 3;
                let painted = ask.coverage[y * coverage.stride as usize + x] > 0;
                let from = &ask.image[y * image.stride as usize + x * 3..][..3];
                ask.result[i..i + 3].copy_from_slice(if painted { &mean } else { from });
            }
        }
        Ok(RetouchGenerated {
            model: "mean-fill".into(),
            model_key: "mean-fill/1".into(),
            summary: None,
        })
    }
}

/// A retouch request for a 64x48 region, as the app will send it: the image
/// in handle 2, the coverage in 0 and the result in 1, so the order the
/// handles travel in is the descriptors', not the fields'.
fn retouch_request() -> RetouchGenerate {
    let mut image = mask_request(None).image;
    image.region.rect = [0.25, 0.25, 0.5, 0.5];
    image.handle = 2;
    let coverage = Buffer {
        handle: 0,
        bytes: 64 * 48,
        stride: 64,
        channels: 1,
        meaning: Meaning::Coverage,
        ..image
    };
    let result = Buffer {
        handle: 1,
        access: Access::Write,
        ..image
    };
    RetouchGenerate {
        generator: "remove".into(),
        image,
        coverage,
        result,
        image_key: "0123456789abcdef".into(),
    }
}

#[test]
fn a_retouch_generator_writes_its_result_from_checked_requests() {
    let _mapping = mapping();
    let host = MockHost::start_with_options(
        Extension::new().retouch_generator("remove", Fill),
        ServeOptions { api: 3 },
        |_, _| Ok(Value::Null),
    );
    let mut settings = serde_json::Map::new();
    settings.insert("key".into(), json!(""));
    let hello = host
        .hello_with(Hello {
            settings,
            ..MockHost::hello_params()
        })
        .unwrap();
    assert_eq!(hello.implements, ["retouch-generator/remove"]);
    // The left half painted.
    let coverage: Vec<u8> = (0..48usize)
        .flat_map(|_| (0..64usize).map(|x| if x < 32 { 255 } else { 0 }))
        .collect();
    let error = host
        .generate_retouch(retouch_request(), &image(), &coverage)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NeedsSetup);
    host.event(AppEvent::SettingChanged(SettingChanged {
        id: "key".into(),
        value: json!("k"),
    }));
    let (answer, result) = host
        .generate_retouch(retouch_request(), &image(), &coverage)
        .unwrap();
    assert_eq!(answer.model, "mean-fill");
    let source = image();
    for y in 0..48usize {
        for x in 0..64usize {
            let i = (y * 64 + x) * 3;
            if x >= 32 {
                assert_eq!(result[i..i + 3], source[i..i + 3], "{x},{y}");
            } else {
                assert_eq!(result[i + 1..i + 3], [7, 9], "{x},{y}");
            }
        }
    }
    // Off the contract, the handler is never called.
    let mut sideways = retouch_request();
    sideways.coverage.access = Access::Write;
    assert_eq!(
        host.generate_retouch(sideways, &image(), &coverage)
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    let mut other = retouch_request();
    other.generator = "inpaint".into();
    assert_eq!(
        host.generate_retouch(other, &image(), &coverage)
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    host.finish().unwrap();
}

#[test]
fn a_program_serving_api_2_refuses_a_retouch_request() {
    let _mapping = mapping();
    let host = MockHost::start_with_options(
        Extension::new().retouch_generator("remove", Fill),
        ServeOptions { api: 2 },
        |_, _| Ok(Value::Null),
    );
    host.hello().unwrap();
    // The mock refuses to send it, as the app does.
    let error = host
        .generate_retouch(retouch_request(), &image(), &[0; 64 * 48])
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    // Sent anyway, without handles, the program refuses it too.
    let id = host.send_request(AppRequest::RetouchGenerate(retouch_request()));
    let error = host.wait(id).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("api 3"), "{error}");
    host.finish().unwrap();
}

/// A delivery's three requests, of two files in `/out`, as the app sends
/// them: the second without a UUID, as a photo an older release added.
fn delivery() -> (ExportBegin, Vec<ExportFile>, ExportEnd) {
    let folder = std::path::PathBuf::from(if cfg!(windows) { "C:\\out" } else { "/out" });
    let file = |index: u32, name: &str, uuid: Option<&str>| ExportFile {
        delivery: "7".into(),
        destination: "web".into(),
        index,
        path: folder.join(name),
        name: name.into(),
        width: Some(300),
        height: Some(200),
        captured: None,
        photo_uuid: uuid.map(str::to_string),
        catalog: Some(CatalogFacts {
            label: Some("yellow".into()),
            rating: 5,
            ..Default::default()
        }),
    };
    (
        ExportBegin {
            delivery: "7".into(),
            destination: "web".into(),
            folder: Some(folder.clone()),
            count: 2,
            options: json!({"heading": "Wedding"}).as_object().unwrap().clone(),
        },
        vec![
            file(1, "b.jpg", None),
            file(0, "a.jpg", Some("0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f")),
        ],
        ExportEnd {
            delivery: "7".into(),
            destination: "web".into(),
            files: 2,
            cancelled: false,
        },
    )
}

/// Sends a whole delivery, returning `export.end`'s answer.
fn deliver(
    host: &MockHost,
    (begin, files, end): (ExportBegin, Vec<ExportFile>, ExportEnd),
) -> Result<ExportEnded, RemoteError> {
    host.request(AppRequest::ExportBegin(begin))?;
    for file in files {
        host.request(AppRequest::ExportFile(file))?;
    }
    let answer = host.request(AppRequest::ExportEnd(end))?;
    Ok(serde_json::from_value(answer).unwrap())
}

#[test]
fn an_export_destination_gets_checked_deliveries_and_its_answer_is_checked() {
    let (seen, received) = mpsc::channel();
    let host = MockHost::start_with_options(
        Extension::new().export_destination(
            "web",
            collected(move |cx: &Context, delivery: Delivery| {
                cx.progress(Some(0.5), Some("Uploading"));
                let names: Vec<String> = delivery
                    .files
                    .iter()
                    .map(|f| format!("{} {}", f.name, f.photo_uuid.as_deref().unwrap_or("-")))
                    .collect();
                seen.send(names).unwrap();
                let heading = delivery.begin.option_str("heading").unwrap_or("untitled");
                Ok(ExportEnded {
                    files: delivery
                        .files
                        .iter()
                        .map(|f| FileResult {
                            index: f.index,
                            result: Sent::Sent,
                            message: None,
                            remote_id: Some(f.name.clone()),
                            // A newline makes the answer invalid; `bad` asks
                            // for it.
                            url: Some(if heading == "bad" {
                                "https://x\ny".into()
                            } else {
                                format!("https://example.com/{}", f.name)
                            }),
                        })
                        .collect(),
                    message: Some(format!("Published {heading}")),
                    location: Some("https://example.com/out".into()),
                })
            }),
        ),
        ServeOptions { api: 4 },
        |_, _| Ok(Value::Null),
    );
    assert_eq!(host.hello().unwrap().implements, ["export-destination/web"]);
    let ended = deliver(&host, delivery()).unwrap();
    assert_eq!(ended.files.len(), 2);
    assert_eq!(ended.message.as_deref(), Some("Published Wedding"));
    // The files as they came, the one without a UUID without it.
    assert_eq!(
        received.recv().unwrap(),
        ["b.jpg -", "a.jpg 0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f"]
    );
    // Off the contract, the handler is never called.
    let (mut begin, mut files, end) = delivery();
    begin.destination = "print".into();
    assert_eq!(
        host.request(AppRequest::ExportBegin(begin))
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    let (begin, _, _) = delivery();
    host.request(AppRequest::ExportBegin(begin)).unwrap();
    files[0].catalog.as_mut().unwrap().label = Some("orange".into());
    files[1].path = "b.jpg".into();
    for file in files {
        let error = host.request(AppRequest::ExportFile(file)).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }
    // An end must count the files received: none here. The delivery stays
    // open, as the app stops it next.
    assert!(host.request(AppRequest::ExportEnd(end.clone())).is_err());
    let ended = host
        .request(AppRequest::ExportEnd(ExportEnd { files: 0, ..end }))
        .unwrap();
    assert_eq!(ended["files"], json!([]));
    assert_eq!(received.recv().unwrap(), Vec::<String>::new());
    // A file or an end for a delivery that never began is refused.
    let (_, files, end) = delivery();
    let error = host
        .request(AppRequest::ExportFile(files[0].clone()))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(host.request(AppRequest::ExportEnd(end)).is_err());
    // An answer off the contract goes to the app as an error.
    let (mut begin, files, end) = delivery();
    begin.options = json!({"heading": "bad"}).as_object().unwrap().clone();
    let error = deliver(&host, (begin, files, end)).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    host.finish().unwrap();
}

#[test]
fn a_delivery_keeps_its_order_and_a_stopped_one_is_forgotten() {
    let (seen, received) = mpsc::channel();
    let host = MockHost::start_with_options(
        Extension::new().export_destination(
            "web",
            collected(move |_: &Context, delivery: Delivery| {
                seen.send(delivery.files.len()).unwrap();
                Ok(ExportEnded::default())
            }),
        ),
        ServeOptions { api: 4 },
        |_, _| Ok(Value::Null),
    );
    host.hello().unwrap();
    let (begin, files, end) = delivery();
    host.request(AppRequest::ExportBegin(begin.clone()))
        .unwrap();
    // Begun twice, a file past the count or twice: refused.
    assert!(
        host.request(AppRequest::ExportBegin(begin.clone()))
            .is_err()
    );
    let mut past = files[0].clone();
    past.index = 2;
    assert!(host.request(AppRequest::ExportFile(past)).is_err());
    host.request(AppRequest::ExportFile(files[0].clone()))
        .unwrap();
    assert!(
        host.request(AppRequest::ExportFile(files[0].clone()))
            .is_err()
    );
    // Stopped: the delivery is forgotten, its later requests refused, and
    // the same id can begin again.
    host.event(AppEvent::ExportStopped(ExportStopped {
        delivery: "7".into(),
        destination: "web".into(),
    }));
    assert!(host.request(AppRequest::ExportEnd(end.clone())).is_err());
    host.request(AppRequest::ExportBegin(begin)).unwrap();
    for file in files {
        host.request(AppRequest::ExportFile(file)).unwrap();
    }
    host.request(AppRequest::ExportEnd(end)).unwrap();
    assert_eq!(received.recv().unwrap(), 2);
    host.finish().unwrap();
}

#[test]
fn a_program_serving_api_3_refuses_a_delivery() {
    let host = MockHost::start_with_options(
        Extension::new().export_destination(
            "web",
            collected(|_: &Context, _: Delivery| Ok(ExportEnded::default())),
        ),
        ServeOptions { api: 3 },
        |_, _| Ok(Value::Null),
    );
    host.hello().unwrap();
    let (begin, files, end) = delivery();
    for request in [
        AppRequest::ExportBegin(begin),
        AppRequest::ExportFile(files[0].clone()),
        AppRequest::ExportEnd(end),
    ] {
        let error = host.request(request).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert!(error.message.contains("api 4"), "{error}");
    }
    host.finish().unwrap();
}

/// A raw converter: `raw.open` says whether a file is taken, `raw.strip`
/// fills the mapped buffer, the API gate refuses older programs, and an
/// unknown converter is refused.
#[test]
fn raw_converter_opens_and_fills_strips() {
    use rawmakase_extension::protocol::method::{RawOpen, RawOpened, RawStrip};
    use rawmakase_extension::{RawAsk, RawConverter};

    struct Gradient;
    impl RawConverter for Gradient {
        fn open(&mut self, _cx: &Context, open: RawOpen) -> Result<RawOpened, RemoteError> {
            Ok(RawOpened {
                supported: open.path.extension().is_some_and(|e| e == "3fr"),
                recovered: true,
            })
        }
        fn strip(&mut self, _cx: &Context, ask: RawAsk<'_>) -> Result<(), RemoteError> {
            let b = &ask.request.buffer;
            for y in 0..b.height as usize {
                for x in 0..b.width as usize {
                    let at = y * b.stride as usize + x * 12;
                    let row = ask.request.y0 as f32 + y as f32;
                    let px: [f32; 3] = [row, x as f32, 0.5];
                    for (c, v) in px.iter().enumerate() {
                        ask.out[at + c * 4..at + c * 4 + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
            Ok(())
        }
    }

    let serve = ServeOptions { api: 7 };
    let mock = MockHost::start_with_options(
        Extension::new().raw_converter("engine", Gradient),
        serve,
        |_, _| Ok(Value::Null),
    );
    mock.hello().expect("hello");
    let open = |path: &str| RawOpen {
        converter: "engine".into(),
        path: path.into(),
        identity: "size-digest".into(),
        width: 8,
        height: 6,
    };
    let opened = mock.raw_open(open("/photos/a.3fr")).expect("open");
    assert!(opened.supported && opened.recovered);
    let opened = mock.raw_open(open("/photos/b.nef")).expect("open");
    assert!(!opened.supported);

    let (width, rows) = (8u32, 3u32);
    let strip = RawStrip {
        converter: "engine".into(),
        path: "/photos/a.3fr".into(),
        identity: "size-digest".into(),
        y0: 2,
        y1: 2 + rows,
        buffer: Buffer {
            handle: 0,
            bytes: u64::from(width * rows * 12),
            width,
            height: rows,
            stride: width * 12,
            channels: 3,
            sample: Sample::F32,
            meaning: RawStrip::PIXELS,
            region: Region {
                space: Space::Camera,
                rect: [0.0, 2.0 / 6.0, 1.0, 5.0 / 6.0],
                scale: 1.0,
                overlap: 0,
            },
            access: Access::Write,
        },
    };
    let id = mock.send_raw_strip(strip.clone()).expect("send");
    let bytes = mock.wait_raw_strip(id).expect("strip");
    let px = |x: usize, y: usize, c: usize| -> f32 {
        let at = y * (width as usize * 12) + x * 12 + c * 4;
        f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    };
    assert_eq!(px(0, 0, 0), 2.0);
    assert_eq!(px(3, 1, 0), 3.0);
    assert_eq!(px(3, 1, 1), 3.0);
    assert_eq!(px(7, 2, 2), 0.5);

    // An unknown converter is refused.
    let mut unknown = strip;
    unknown.converter = "other".into();
    let id = mock.send_raw_strip(unknown).expect("send");
    let err = mock.wait_raw_strip(id).expect_err("unknown converter");
    assert_eq!(err.code, ErrorCode::InvalidRequest);
    assert!(err.message.contains("other"), "{}", err.message);

    // A program serving an older api never sees raw requests.
    let older = MockHost::start_with_options(
        Extension::new().raw_converter("engine", Gradient),
        ServeOptions { api: 2 },
        |_, _| Ok(Value::Null),
    );
    older.hello().expect("hello");
    let err = older.raw_open(open("/photos/a.3fr")).expect_err("gated");
    assert_eq!(err.code, ErrorCode::InvalidRequest);
}
