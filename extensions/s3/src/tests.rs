//! Whole deliveries through the SDK's transport, to a small S3 server here.
use crate::target::SLOTS;
use rawmakase_extension::ServeOptions;
use rawmakase_extension::mock::{MockHost, Recorded};
use rawmakase_extension::protocol::manifest::Manifest;
use rawmakase_extension::protocol::method::{
    AppEvent, AppRequest, ExportBegin, ExportEnd, ExportEnded, ExportFile, ExportStopped, Sent,
};
use rawmakase_extension::{ErrorCode, RemoteError};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Headers = BTreeMap<String, String>;

/// An object of the fake bucket.
#[derive(Clone)]
struct Object {
    headers: Headers,
    body: Vec<u8>,
}

type NoHeads = Arc<Mutex<(usize, u16)>>;
const WRITE_ONLY: (usize, u16) = (usize::MAX, 403);

/// What the server does with a `PUT`, by its place among them.
type Put = Box<dyn Fn(usize) -> Reply + Send + Sync>;

enum Reply {
    /// Stores it, unless `If-None-Match` finds another.
    Store,
    /// Stores it and drops the connection before answering.
    StoreAndHangUp,
    /// Answers nothing until the server is dropped or `release` is set.
    Hang,
    Refuse(u16, &'static str, &'static str),
}

/// A bucket over HTTP on this computer: `HEAD` and single `PUT`s.
struct Server {
    endpoint: String,
    objects: Arc<Mutex<BTreeMap<String, Object>>>,
    puts: Arc<Mutex<Vec<String>>>,
    /// How many `HEAD`s answer with an error status, and which: 403 for all,
    /// as with a key that may only write.
    no_heads: NoHeads,
}

impl Server {
    fn start(put: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            objects: Default::default(),
            puts: Default::default(),
            no_heads: Default::default(),
        };
        let put: Arc<Put> = Arc::new(Box::new(put));
        let (objects, puts, no_heads) = (
            server.objects.clone(),
            server.puts.clone(),
            server.no_heads.clone(),
        );
        // The thread ends with the test's process.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (put, objects) = (put.clone(), objects.clone());
                let (puts, no_heads) = (puts.clone(), no_heads.clone());
                std::thread::spawn(move || {
                    answer(stream, &put, &objects, &puts, &no_heads);
                });
            }
        });
        server
    }

    fn keys(&self) -> Vec<String> {
        self.objects.lock().unwrap().keys().cloned().collect()
    }

    fn put(&self, key: &str, body: &[u8]) {
        let object = Object {
            headers: Headers::new(),
            body: body.to_vec(),
        };
        self.objects.lock().unwrap().insert(key.into(), object);
    }

    fn body(&self, key: &str) -> Vec<u8> {
        self.objects.lock().unwrap()[key].body.clone()
    }
}

fn answer(
    mut stream: TcpStream,
    put: &Put,
    objects: &Mutex<BTreeMap<String, Object>>,
    puts: &Mutex<Vec<String>>,
    no_heads: &Mutex<(usize, u16)>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request = String::new();
    if reader.read_line(&mut request).unwrap_or(0) == 0 {
        return;
    }
    let mut words = request.split(' ');
    let (method, url) = (words.next().unwrap(), words.next().unwrap());
    let path = url.split('?').next().unwrap();
    let key = decoded(
        path.strip_prefix("/photos/")
            .expect("the bucket in the path"),
    );
    let mut headers = Headers::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim().split_once(':') else {
            break;
        };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
    }
    let mut send = |status: u16, more: &str, body: &str| {
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nConnection: close\r\nETag: \"e\"\r\n{more}\r\n{body}"
        );
    };
    if method == "HEAD" {
        let found = objects.lock().unwrap().get(&key).cloned();
        let mut no_heads = no_heads.lock().unwrap();
        return match found {
            _ if no_heads.0 > 0 => {
                no_heads.0 -= 1;
                send(no_heads.1, "", "")
            }
            None => send(404, "", ""),
            Some(object) => {
                let mut more = format!("Content-Length: {}\r\n", object.body.len());
                for (name, value) in &object.headers {
                    if name.starts_with("x-amz-meta-") {
                        more += &format!("{name}: {value}\r\n");
                    }
                }
                send(200, &more, "")
            }
        };
    }
    assert_eq!(method, "PUT");
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let number = {
        let mut puts = puts.lock().unwrap();
        puts.push(key.clone());
        puts.len() - 1
    };
    let store = |body| {
        let mut objects = objects.lock().unwrap();
        if headers.contains_key("if-none-match") && objects.contains_key(&key) {
            return false;
        }
        let headers = headers.clone();
        objects.insert(key.clone(), Object { headers, body });
        true
    };
    match put(number) {
        Reply::Store => match store(body) {
            true => send(200, "Content-Length: 0\r\n", ""),
            false => send(412, "Content-Length: 0\r\n", ""),
        },
        Reply::StoreAndHangUp => {
            store(body);
        }
        Reply::Hang => std::thread::sleep(Duration::from_secs(60)),
        Reply::Refuse(status, code, message) => {
            let body = format!("<Error><Code>{code}</Code><Message>{message}</Message></Error>");
            send(
                status,
                &format!("Content-Length: {}\r\n", body.len()),
                &body,
            )
        }
    }
}

/// A URL path's text.
fn decoded(path: &str) -> String {
    let (mut bytes, mut out) = (path.bytes(), Vec::new());
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
                u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap()
            }
            b => b,
        });
    }
    String::from_utf8(out).unwrap()
}

fn settings(endpoint: &str) -> Value {
    json!({
        "name": "S3", "endpoint": endpoint, "bucket": "photos", "region": "auto",
        "path-style": true,
        "access-key": "test-key", "secret-key": "test-secret",
    })
}

/// The program, its settings those of `server`.
fn host(settings: Value) -> MockHost {
    let host = MockHost::start_with_options(crate::extension(), ServeOptions { api: 6 }, |_, _| {
        Ok(Value::Null)
    });
    let mut hello = MockHost::hello_params();
    hello.settings = settings.as_object().unwrap().clone();
    let reply = host.hello_with(hello).unwrap();
    assert_eq!(
        reply.implements,
        SLOTS.map(|slot| format!("export-destination/bucket{slot}"))
    );
    host
}

fn begin(folder: Option<&Path>, count: u32, options: Value) -> AppRequest {
    AppRequest::ExportBegin(ExportBegin {
        delivery: "1".into(),
        destination: "bucket".into(),
        folder: folder.map(Into::into),
        count,
        options: options.as_object().unwrap().clone(),
    })
}

/// The `export.file` of a file written at `path` with its name as content.
fn file(index: u32, path: &Path) -> AppRequest {
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, &name).unwrap();
    AppRequest::ExportFile(ExportFile {
        delivery: "1".into(),
        destination: "bucket".into(),
        index,
        path: path.into(),
        name,
        width: None,
        height: None,
        captured: None,
        photo_uuid: Some("0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f".into()),
        catalog: None,
    })
}

fn end(files: u32, cancelled: bool) -> AppRequest {
    AppRequest::ExportEnd(ExportEnd {
        delivery: "1".into(),
        destination: "bucket".into(),
        files,
        cancelled,
    })
}

/// Exports `names` into `folder` and sends them with `options`.
fn deliver(
    host: &MockHost,
    folder: &Path,
    names: &[&str],
    options: Value,
) -> Result<ExportEnded, RemoteError> {
    let count = names.len() as u32;
    host.request(begin(Some(folder), count, options))?;
    for (index, name) in (0..).zip(names) {
        host.request(file(index, &folder.join(name)))?;
    }
    let ended = host.request(end(count, false))?;
    Ok(serde_json::from_value(ended).unwrap())
}

/// Each result and why, by index.
fn unsent(ended: &ExportEnded) -> Vec<(u32, Sent, &str)> {
    ended
        .files
        .iter()
        .map(|f| (f.index, f.result, f.message.as_deref().unwrap_or_default()))
        .collect()
}

const THERE: &str = "already exists in the bucket, not replaced";

/// The manifest declares what the program serves and what the code reads, and
/// its targets differ in nothing but their ids, their order and their names.
#[test]
fn the_manifest_and_the_program_agree() {
    let manifest = Manifest::parse(include_str!("../rawmakase-extension.toml")).unwrap();
    assert_eq!(
        manifest.extension.version.to_string(),
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        manifest.program.unwrap().path,
        env!("CARGO_PKG_NAME"),
        "the program's name"
    );
    let (chooser, settings) = manifest.settings.split_first().unwrap();
    assert_eq!(chooser.id, "target");
    let destinations = &manifest.export_destinations;
    assert_eq!(destinations.len(), SLOTS.len());
    let read = self::settings("");
    let fields = read.as_object().unwrap().len();
    assert_eq!(settings.len(), fields * SLOTS.len());
    for (n, slot) in SLOTS.into_iter().enumerate() {
        let target = &settings[n * fields..][..fields];
        for (setting, first) in target.iter().zip(settings) {
            assert!(read.get(&first.id).is_some(), "{}", first.id);
            let mut like = first.clone();
            like.id += slot;
            like.visible_when.as_mut().unwrap().equals = json!((n + 1).to_string());
            if first.id == "name" && n > 0 {
                like.default = json!("");
            }
            assert_eq!(*setting, like);
        }
        let destination = &destinations[n];
        assert_eq!(destination.id, format!("bucket{slot}"));
        assert_eq!(destination.name_setting, Some(format!("name{slot}")));
        assert_eq!(destination.options, destinations[0].options);
    }
    let options: Vec<_> = destinations[0]
        .options
        .iter()
        .map(|o| (o.id.as_str(), &o.default))
        .collect();
    assert_eq!(
        options,
        [
            ("folder", &json!("")),
            ("overwrite", &json!(false)),
            ("delete-local", &json!(false))
        ]
    );
}

/// Each target has its own storage, key and deliveries.
#[test]
fn each_target_sends_to_its_own_bucket() {
    let dir = tempfile::tempdir().unwrap();
    let (site, backup) = (
        Server::start(|_| Reply::Store),
        Server::start(|_| Reply::Store),
    );
    let mut both = settings(&site.endpoint);
    for (id, value) in settings(&backup.endpoint).as_object().unwrap() {
        both[format!("{id}-3")] = value.clone();
    }
    both["name-3"] = json!("Backup");
    both["secret-key-3"] = json!("");
    let to_third = |request| match request {
        AppRequest::ExportBegin(mut r) => {
            r.destination = "bucket-3".into();
            AppRequest::ExportBegin(r)
        }
        AppRequest::ExportFile(mut r) => {
            r.destination = "bucket-3".into();
            AppRequest::ExportFile(r)
        }
        AppRequest::ExportEnd(mut r) => {
            r.destination = "bucket-3".into();
            AppRequest::ExportEnd(r)
        }
        other => other,
    };
    let host = host(both.clone());
    // The first one's key isn't taken for the third's.
    let error = host
        .request(to_third(begin(Some(dir.path()), 1, json!({}))))
        .unwrap_err();
    assert!(
        error
            .message
            .starts_with("set the secret access key of Backup in"),
        "{error}"
    );
    host.finish().unwrap();

    both["secret-key-3"] = json!("test-secret");
    let host = self::host(both);
    let out = dir.path().join("Wedding");
    deliver(&host, &out, &["a.jpg"], json!({})).unwrap();
    for request in [
        begin(Some(&out), 1, json!({})),
        file(0, &out.join("b.jpg")),
        end(1, false),
    ] {
        host.request(to_third(request)).unwrap();
    }
    assert_eq!(site.keys(), ["Wedding/a.jpg"]);
    assert_eq!(backup.keys(), ["Wedding/b.jpg"]);
    host.finish().unwrap();
}

#[test]
fn an_export_goes_to_the_folder_chosen_or_to_one_named_after_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::Store);
    let host = host(settings(&server.endpoint));
    let out = dir.path().join("Wedding");
    let ended = deliver(&host, &out, &["a.jpg", "b 1.jpg"], json!({"folder": ""})).unwrap();
    assert_eq!(ended.files, []);
    assert_eq!(ended.message.as_deref(), Some("Uploaded to photos/Wedding"));
    deliver(&host, &out, &["c.png"], json!({"folder": "Ola & Tomek"})).unwrap();
    assert_eq!(
        server.keys(),
        ["Ola & Tomek/c.png", "Wedding/a.jpg", "Wedding/b 1.jpg"]
    );
    assert_eq!(server.body("Wedding/b 1.jpg"), b"b 1.jpg");
    let objects = server.objects.lock().unwrap();
    let headers = &objects["Ola & Tomek/c.png"].headers;
    assert_eq!(headers["content-type"], "image/png");
    // The photo's UUID stays here: a bucket may be public.
    assert!(!headers.values().any(|v| v.contains("0b7c3f9e")));
    drop(objects);
    let progress = host.recorded().into_iter().any(
        |r| matches!(r, Recorded::Progress { text: Some(t), .. } if t.starts_with("Uploading: ")),
    );
    assert!(progress);
    host.finish().unwrap();
}

#[test]
fn a_file_already_there_is_replaced_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::Store);
    server.put("Wedding/a.jpg", b"theirs");
    let host = host(settings(&server.endpoint));
    let out = dir.path().join("Wedding");
    let ended = deliver(&host, &out, &["a.jpg", "b.jpg"], json!({})).unwrap();
    assert_eq!(unsent(&ended), [(0, Sent::Skipped, THERE)]);
    assert_eq!(server.body("Wedding/a.jpg"), b"theirs");
    // Not even sent to be refused.
    assert_eq!(*server.puts.lock().unwrap(), ["Wedding/b.jpg"]);

    // With a key that may only write, the write itself is refused.
    *server.no_heads.lock().unwrap() = WRITE_ONLY;
    let ended = deliver(&host, &out, &["a.jpg"], json!({"overwrite": false})).unwrap();
    assert_eq!(unsent(&ended), [(0, Sent::Skipped, THERE)]);
    assert_eq!(ended.message, None);
    assert_eq!(server.body("Wedding/a.jpg"), b"theirs");

    let ended = deliver(&host, &out, &["a.jpg"], json!({"overwrite": true})).unwrap();
    assert_eq!(ended.files, []);
    assert_eq!(server.body("Wedding/a.jpg"), b"a.jpg");
    host.finish().unwrap();
}

/// With Delete after upload, what was sent goes from the folder; what wasn't,
/// and what isn't the export's, stays.
#[test]
fn only_files_that_were_sent_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("Wedding");
    let listed = || {
        let mut names: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let server = Server::start(|_| Reply::Store);
    server.put("Wedding/b.jpg", b"theirs");
    let host = host(settings(&server.endpoint));
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("mine.jpg"), "mine").unwrap();
    let names = ["a.jpg", "b.jpg", "c.jpg"];
    let ended = deliver(&host, &out, &names, json!({"delete-local": true})).unwrap();
    assert_eq!(unsent(&ended), [(1, Sent::Skipped, THERE)]);
    assert_eq!(listed(), ["b.jpg", "mine.jpg"]);
    // Off, as it is unless chosen, nothing is deleted.
    deliver(&host, &out, &["d.jpg"], json!({})).unwrap();
    assert_eq!(listed(), ["b.jpg", "d.jpg", "mine.jpg"]);
    host.finish().unwrap();
}

/// A file written again after it went up isn't the one in the bucket.
#[test]
fn a_file_changed_since_its_upload_is_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::Store);
    let host = host(settings(&server.endpoint));
    let path = dir.path().join("a.jpg");
    let options = json!({"folder": "o", "delete-local": true});
    host.request(begin(Some(dir.path()), 1, options)).unwrap();
    host.request(file(0, &path)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.keys().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::write(&path, "another export").unwrap();
    let ended = serde_json::from_value(host.request(end(1, false)).unwrap()).unwrap();
    let ended: ExportEnded = ended;
    assert_eq!(ended.files, []);
    let said = "Uploaded to photos/o. 1 exported file wasn't deleted (a.jpg: it changed since)";
    assert_eq!(ended.message.as_deref(), Some(said));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "another export");
    host.finish().unwrap();
}

/// An endpoint that sends the upload elsewhere (to a login page, from
/// `http://` to `https://`) stored nothing: the file fails, says why, and
/// stays even with Delete after upload.
#[test]
fn a_redirect_is_not_an_upload() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                let lower = line.to_ascii_lowercase();
                if let Some(n) = lower.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap_or(0);
                }
                line.clear();
            }
            // Read whole, so closing sends no reset in place of the answer.
            let _ = std::io::copy(&mut reader.take(length), &mut std::io::sink());
            let _ = write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: https://example.com/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    let host = host(settings(&endpoint));
    let out = dir.path().join("out");
    let options = json!({"delete-local": true});
    let ended = deliver(&host, &out, &["a.jpg"], options).unwrap();
    let files = unsent(&ended);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].1, Sent::Failed);
    assert!(files[0].2.contains("HTTP 302"), "{files:?}");
    assert!(out.join("a.jpg").exists());
    host.finish().unwrap();
}

#[test]
fn two_photos_of_one_name_do_not_replace_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::Store);
    let host = host(settings(&server.endpoint));
    let options = json!({"folder": "Trip", "overwrite": true});
    host.request(begin(None, 2, options)).unwrap();
    for (index, folder) in [(0, "one"), (1, "two")] {
        host.request(file(index, &dir.path().join(folder).join("a.jpg")))
            .unwrap();
    }
    let ended = serde_json::from_value(host.request(end(2, false)).unwrap()).unwrap();
    assert_eq!(
        unsent(&ended),
        [(
            1,
            Sent::Failed,
            "another photo of this export has the same file name"
        )]
    );
    assert_eq!(server.puts.lock().unwrap().len(), 1);
    host.finish().unwrap();
}

#[test]
fn what_is_not_set_up_is_said_before_any_file_goes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("Wedding");
    for (change, says) in [
        (
            json!({"bucket": " "}),
            "set the bucket of S3 in Preferences",
        ),
        (
            json!({"endpoint": "", "access-key": "", "secret-key": ""}),
            "set the endpoint, the access key ID and the secret access key of S3 in",
        ),
        (
            json!({"endpoint": "storage.example.com"}),
            "must start with https://",
        ),
    ] {
        let mut settings = settings("http://127.0.0.1:9");
        for (id, value) in change.as_object().unwrap() {
            settings[id] = value.clone();
        }
        let host = host(settings);
        let error = deliver(&host, &out, &["a.jpg"], json!({})).unwrap_err();
        assert_eq!(error.code, ErrorCode::NeedsSetup);
        assert!(error.message.contains(says), "{error}");
        assert!(!error.message.contains("test-secret"));
        host.finish().unwrap();
    }
    // Beside originals in several folders there is no name to take.
    let host = host(settings("http://127.0.0.1:9"));
    let error = host.request(begin(None, 1, json!({}))).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("enter a Bucket folder"), "{error}");
    host.finish().unwrap();
}

/// A wrong key fails every file, so those after the first aren't tried.
#[test]
fn a_refused_key_ends_the_delivery_with_the_servers_reason() {
    let dir = tempfile::tempdir().unwrap();
    let server =
        Server::start(|_| Reply::Refuse(403, "SignatureDoesNotMatch", "The signature is wrong."));
    let host = host(settings(&server.endpoint));
    let names: Vec<String> = (0..20).map(|i| format!("{i}.jpg")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let ended = deliver(&host, &dir.path().join("out"), &names, json!({})).unwrap();
    let files = unsent(&ended);
    assert_eq!(files.len(), 20);
    for (_, result, why) in files {
        assert_eq!(result, Sent::Failed);
        assert_eq!(why, "The signature is wrong (SignatureDoesNotMatch)");
    }
    // One for each of the three threads at most.
    assert!(server.puts.lock().unwrap().len() <= 3);
    host.finish().unwrap();
}

/// Without a connection every file would be tried three times over seconds.
#[test]
fn a_server_out_of_reach_ends_the_delivery() {
    let dir = tempfile::tempdir().unwrap();
    // Hangs up at once. A port nobody listens on would do, but Windows takes
    // seconds to say so.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || listener.incoming().for_each(drop));
    let host = host(settings(&endpoint));
    let names: Vec<String> = (0..30).map(|i| format!("{i}.jpg")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let began = Instant::now();
    let ended = deliver(&host, &dir.path().join("out"), &names, json!({})).unwrap();
    assert!(began.elapsed() < Duration::from_secs(20));
    let files = unsent(&ended);
    assert_eq!(files.len(), 30);
    for (_, result, why) in files {
        assert_eq!(result, Sent::Failed);
        assert!(why.starts_with("the connection failed"), "{why}");
    }
    host.finish().unwrap();
}

#[test]
fn a_file_refused_alone_is_named_and_the_others_go() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|n| match n {
        0 => Reply::Refuse(400, "InvalidArgument", "Not a photo\nof ours"),
        _ => Reply::Store,
    });
    let host = host(settings(&server.endpoint));
    let ended = deliver(&host, &dir.path().join("o"), &["a.jpg", "b.jpg"], json!({})).unwrap();
    let files = unsent(&ended);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].2, "Not a photo of ours (InvalidArgument)");
    assert_eq!(server.keys().len(), 1);
    host.finish().unwrap();
}

/// A server too busy is tried again, for the look before the write too.
#[test]
fn a_passing_fault_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|n| match n {
        0 => Reply::Refuse(503, "SlowDown", "Reduce your request rate"),
        _ => Reply::Store,
    });
    *server.no_heads.lock().unwrap() = (1, 503);
    let host = host(settings(&server.endpoint));
    let ended = deliver(&host, &dir.path().join("o"), &["a.jpg"], json!({})).unwrap();
    assert_eq!(ended.files, []);
    assert_eq!(server.keys(), ["o/a.jpg"]);
    assert_eq!(server.puts.lock().unwrap().len(), 2);
    host.finish().unwrap();
}

/// While the server can't say whether a file is there, nothing is written:
/// storage that ignores `If-None-Match` would replace it.
#[test]
fn a_file_that_cannot_be_looked_for_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    for status in [429, 503] {
        let server = Server::start(|_| Reply::Store);
        *server.no_heads.lock().unwrap() = (usize::MAX, status);
        let host = host(settings(&server.endpoint));
        let ended = deliver(&host, &dir.path().join("o"), &["a.jpg"], json!({})).unwrap();
        assert_eq!(unsent(&ended)[0].1, Sent::Failed, "{status}");
        assert_eq!(server.keys(), Vec::<String>::new());
        host.finish().unwrap();
    }
}

/// An answer lost after the file was stored: with a key that may look, the
/// file is found to be this upload's. With one that may not, it is neither
/// said to be sent nor taken for somebody else's.
#[test]
fn a_lost_answer_is_looked_up_or_said_to_be_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::StoreAndHangUp);
    let host = host(settings(&server.endpoint));
    let ended = deliver(&host, &dir.path().join("o"), &["a.jpg"], json!({})).unwrap();
    assert_eq!(ended.files, []);
    host.finish().unwrap();

    let server = Server::start(|n| match n {
        0 => Reply::StoreAndHangUp,
        _ => Reply::Store,
    });
    *server.no_heads.lock().unwrap() = WRITE_ONLY;
    let host = self::host(settings(&server.endpoint));
    let ended = deliver(&host, &dir.path().join("o"), &["a.jpg"], json!({})).unwrap();
    assert_eq!(
        unsent(&ended),
        [(
            0,
            Sent::Failed,
            "the server didn't confirm the upload; look whether it arrived"
        )]
    );
    host.finish().unwrap();
}

#[test]
fn a_cancelled_export_sends_no_file_still_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    let server = Server::start(move |_| {
        let _ = released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(20));
        Reply::Store
    });
    let host = host(settings(&server.endpoint));
    host.request(begin(Some(dir.path()), 5, json!({"folder": "o"})))
        .unwrap();
    for index in 0..5 {
        host.request(file(index, &dir.path().join(format!("{index}.jpg"))))
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.puts.lock().unwrap().len() < 3 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let id = host.send_request(end(5, true));
    // The end is under way once it reports, and then the three finish.
    host.wait_for(|r| r.iter().any(|r| matches!(r, Recorded::Progress { .. })));
    for _ in 0..3 {
        release.send(()).unwrap();
    }
    let ended: ExportEnded = serde_json::from_value(host.wait(id).unwrap()).unwrap();
    let files = unsent(&ended);
    assert_eq!(files.len(), 2, "{files:?}");
    for (_, result, why) in files {
        assert_eq!((result, why), (Sent::Skipped, "the export was cancelled"));
    }
    assert_eq!(server.keys().len(), 3);
    host.finish().unwrap();
}

/// Stop ends the answer at once, whatever the server does, and nothing more
/// goes up.
#[test]
fn a_stopped_delivery_ends_at_once_and_sends_nothing_more() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Reply::Hang);
    let host = host(settings(&server.endpoint));
    let folder = dir.path();
    host.request(begin(Some(folder), 5, json!({"folder": "o"})))
        .unwrap();
    for index in 0..5 {
        host.request(file(index, &folder.join(format!("{index}.jpg"))))
            .unwrap();
    }
    let id = host.send_request(end(5, false));
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.puts.lock().unwrap().len() < 3 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = Instant::now();
    host.cancel(id);
    assert_eq!(host.wait(id).unwrap_err().code, ErrorCode::Cancelled);
    assert!(stopped.elapsed() < Duration::from_secs(10));
    host.event(AppEvent::ExportStopped(ExportStopped {
        delivery: "1".into(),
        destination: "bucket".into(),
    }));
    // The program takes the next delivery while the old threads wind down.
    host.request(begin(Some(folder), 1, json!({"folder": "o"})))
        .unwrap();
    host.request(end(0, false)).unwrap();
    assert_eq!(server.puts.lock().unwrap().len(), 3);
    assert_eq!(server.keys(), Vec::<String>::new());
    host.finish().unwrap();
}
