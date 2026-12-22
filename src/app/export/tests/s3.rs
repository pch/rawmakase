//! Exports sent to the bundled S3 extension: its built program, found beside
//! the test binary's folder as a release finds it beside the app. Run
//! `cargo build -p rawmakase-s3-upload` first, as `make check` does.
use super::*;
use rawmakase_extensions::secrets::{MemoryStore, Secret, SecretError, SecretStore};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Condvar;

const S3: &str = "rawmakase.s3";
const BUCKET: &str = "rawmakase.s3/bucket";

/// A store whose reads wait until it is opened, as a locked keychain's do.
#[derive(Default)]
struct Locked {
    inner: MemoryStore,
    open: Mutex<bool>,
    opened: Condvar,
}
impl Locked {
    fn lock(&self) {
        *self.open.lock().unwrap() = false;
    }
    fn unlock(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}
impl SecretStore for Locked {
    fn get(&self, account: &str) -> Result<Option<Secret>, SecretError> {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.opened.wait(open).unwrap();
        }
        self.inner.get(account)
    }
    fn set(&self, account: &str, value: &Secret) -> Result<(), SecretError> {
        self.inner.set(account, value)
    }
    fn delete(&self, account: &str) -> Result<(), SecretError> {
        self.inner.delete(account)
    }
}

/// A bucket that has nothing and takes everything; the keys it was sent.
fn bucket() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let keys = Arc::new(Mutex::new(Vec::new()));
    let taken = keys.clone();
    // Ends with the test's process.
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let taken = taken.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                if reader.read_line(&mut request).unwrap_or(0) == 0 {
                    return;
                }
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let status = if request.starts_with("PUT ") {
                    std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap();
                    let path = request.split([' ', '?']).nth(1).unwrap();
                    taken.lock().unwrap().push(path.to_string());
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nETag: \"e\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            });
        }
    });
    (endpoint, keys)
}

/// Turns S3 Upload on in `e`, its settings naming the bucket `photos` at
/// `endpoint`, and its secret key in `store`.
fn set_up(e: &mut Editor, data: &std::path::Path, endpoint: &str, store: Arc<dyn SecretStore>) {
    let program = crate::app::testing::built_program("rawmakase-s3-upload")
        .expect("rawmakase-s3-upload is missing: build it with cargo build -p rawmakase-s3-upload");
    let target = program.parent().unwrap().to_path_buf();
    let host = &mut e.core.extensions;
    *host = crate::app::extensions::Host::with_search_dirs_for_tests(data, vec![target]);
    host.set_enabled(S3, true).unwrap();
    for (id, value) in [
        ("endpoint", endpoint),
        ("bucket", "photos"),
        ("access-key", "test-key"),
    ] {
        host.set_setting(S3, id, value.into()).unwrap();
    }
    host.use_secret_store_for_tests(store);
    host.set_secret(S3, "secret-key", Some("test-secret".into()))
        .unwrap();
}

/// Polls the extensions until `done`.
fn until(e: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done(e) {
        assert!(std::time::Instant::now() < deadline, "waiting for {what}");
        let (outcomes, _) = e.extensions_poll(std::time::Instant::now());
        e.extension_outcomes(outcomes);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn secret_set(e: &Editor) -> bool {
    use crate::app::extensions::secrets::State;
    let s3 = e.core.extensions.get(S3).unwrap();
    matches!(s3.secret("secret-key"), Some(State::Set(_)))
}

#[test]
fn s3_upload_is_offered_once_turned_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = crate::app::extensions::Host::with_search_dirs_for_tests(dir.path(), Vec::new());
    assert!(!host.get(S3).expect("bundled").enabled());
    assert_eq!(host.export_destinations(), []);
    host.set_enabled(S3, true).unwrap();
    let offered = host.export_destinations();
    assert_eq!(offered.len(), 1);
    assert_eq!((offered[0].key.as_str(), &*offered[0].name), (BUCKET, "S3"));
}

/// Send To lists a target by the name the user gave it, only once it has one,
/// and tells two named alike apart.
#[test]
fn targets_are_listed_by_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = crate::app::extensions::Host::with_search_dirs_for_tests(dir.path(), Vec::new());
    host.set_enabled(S3, true).unwrap();
    let mut named = |changes: &[(&str, &str)]| {
        for (id, name) in changes {
            host.set_setting(S3, id, (*name).into()).unwrap();
        }
        let offered = host.export_destinations().into_iter();
        offered.map(|d| (d.key, d.name)).collect::<Vec<_>>()
    };
    let listed = |of: &[(&str, &str)]| -> Vec<(String, String)> {
        of.iter()
            .map(|(id, name)| (format!("{S3}/{id}"), name.to_string()))
            .collect()
    };
    assert_eq!(
        named(&[("name", "Client site"), ("name-3", " Backup\n")]),
        listed(&[("bucket", "Client site"), ("bucket-3", "Backup")])
    );
    assert_eq!(
        named(&[("name-3", "Client site")]),
        listed(&[
            ("bucket", "Client site (S3 target 1)"),
            ("bucket-3", "Client site (S3 target 3)")
        ])
    );
    assert_eq!(
        named(&[("name", "  ")]),
        listed(&[("bucket-3", "Client site")])
    );
    // A name that is what another is told apart by still leaves two labels.
    let shown = named(&[
        ("name", "Client"),
        ("name-3", "Client"),
        ("name-2", "Client (S3 target 1)"),
    ]);
    let labels: std::collections::BTreeSet<_> = shown.iter().map(|(_, l)| l).collect();
    assert_eq!(labels.len(), 3, "{shown:?}");
    // Nor one typed as the label another is given.
    let shown = named(&[("name-4", "Client (S3 target 1) [bucket]")]);
    let labels: std::collections::BTreeSet<_> = shown.iter().map(|(_, l)| l).collect();
    assert_eq!(labels.len(), 4, "{shown:?}");
}

/// An export to a program still starting waits for its `hello`. Renamed
/// meanwhile, its target may be another's: it isn't sent.
#[test]
fn a_target_renamed_while_its_program_starts_gets_nothing() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (endpoint, keys) = bucket();
    let data = dir.path().join("data");
    set_up(&mut e, &data, &endpoint, Arc::new(MemoryStore::default()));
    until(&mut e, "the key", secret_set);
    let mut chosen = settings(&dir.path().join("out"));
    chosen.send_to = Some(BUCKET.into());
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope, chosen)?;
    let host = &mut e.core.extensions;
    let starting = host
        .get(S3)
        .and_then(|x| x.run.as_ref())
        .is_some_and(|r| !r.ready());
    assert!(starting, "the export.begin waits for the program");
    host.set_setting(S3, "name", "Someone else".into()).unwrap();
    wait(&mut e, &ctx);
    let why = "it was renamed Someone else while the export waited";
    until(&mut e, "the refusal", |e| {
        e.core.messages.has_entry_with(why)
    });
    assert_eq!(*keys.lock().unwrap(), Vec::<String>::new());
    Ok(())
}

/// What was queued behind a beginning refused at `hello` isn't sent either: the
/// program never heard of that delivery. Another delivery still goes.
#[test]
fn nothing_queued_behind_a_refused_beginning_is_sent() -> anyhow::Result<()> {
    use crate::app::extensions::Outcome;
    use crate::app::extensions::destinations::{FileFacts, Step};
    use rawmakase_extensions::protocol::ErrorCode;
    let (dir, mut e, ..) = editor()?;
    let (endpoint, keys) = bucket();
    let data = dir.path().join("data");
    set_up(&mut e, &data, &endpoint, Arc::new(MemoryStore::default()));
    until(&mut e, "the key", secret_set);
    let file = dir.path().join("a.jpg");
    std::fs::write(&file, b"jpeg")?;
    let host = &mut e.core.extensions;
    let queue = |host: &mut crate::app::extensions::Host, delivery: &str| {
        let begin = rawmakase_extensions::protocol::method::ExportBegin {
            delivery: delivery.into(),
            destination: String::new(),
            folder: Some(dir.path().to_path_buf()),
            count: 1,
            options: Default::default(),
        };
        let (to, begin) = host.prepare_delivery(BUCKET, begin, None).unwrap();
        host.begin_delivery(&to, begin).unwrap();
        let sent = FileFacts::default().file(delivery, 0, &file, (1, 1));
        host.send_file(&to, sent).unwrap();
        host.end_delivery(&to, delivery, 1, false).unwrap();
    };
    queue(host, "renamed");
    host.set_setting(S3, "name", "Someone else".into()).unwrap();
    queue(host, "current");
    let starting = host.get(S3).and_then(|x| x.run.as_ref());
    assert!(starting.is_some_and(|r| !r.ready()), "all of it waits");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut settled = Vec::new();
    while settled.len() < 6 {
        assert!(std::time::Instant::now() < deadline, "{settled:?}");
        let (outcomes, _) = e.extensions_poll(std::time::Instant::now());
        settled.extend(outcomes.into_iter().filter_map(|o| match o {
            Outcome::Delivery {
                delivery,
                step,
                result,
            } => Some((delivery, step, result.err().map(|e| e.code))),
            _ => None,
        }));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let of = |d: &str| -> Vec<_> {
        let mine = settled.iter().filter(|(delivery, ..)| delivery == d);
        mine.map(|(_, step, code)| (*step, code.clone())).collect()
    };
    assert_eq!(
        of("renamed"),
        [
            (Step::Begin, Some(ErrorCode::InvalidRequest)),
            (Step::File(0), Some(ErrorCode::Cancelled)),
            (Step::End, Some(ErrorCode::Cancelled)),
        ]
    );
    assert_eq!(
        of("current"),
        [
            (Step::Begin, None),
            (Step::File(0), None),
            (Step::End, None)
        ]
    );
    assert_eq!(keys.lock().unwrap().len(), 1);
    Ok(())
}

/// An export waiting its turn isn't sent once its target is another's: the
/// program reads its settings only when the delivery begins.
#[test]
fn a_target_changed_while_an_export_waits_gets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = crate::app::extensions::Host::with_search_dirs_for_tests(dir.path(), Vec::new());
    host.set_enabled(S3, true).unwrap();
    host.set_setting(S3, "name", "Backup".into()).unwrap();
    let begin = rawmakase_extensions::protocol::method::ExportBegin {
        delivery: "1".into(),
        destination: String::new(),
        folder: None,
        count: 1,
        options: Default::default(),
    };
    let (to, begin) = host.prepare_delivery(BUCKET, begin, None).unwrap();
    for (name, why) in [
        ("Client site", "it was renamed Client site while"),
        ("", "S3 target 1 has no name in"),
    ] {
        host.set_setting(S3, "name", name.into()).unwrap();
        let error = host.begin_delivery(&to, begin.clone()).unwrap_err();
        assert!(error.message.starts_with(why), "{error}");
    }
    host.set_setting(S3, "name", "Backup".into()).unwrap();
    host.use_secret_store_for_tests(Arc::new(MemoryStore::default()));
    host.set_secret(S3, "secret-key", Some("new".into()))
        .unwrap();
    let error = host.begin_delivery(&to, begin).unwrap_err();
    assert!(error.message.contains("waiting for the system"), "{error}");
}

/// The targets' fields take each other's place on the page and in the dialog.
/// Sharing one, Undo would put one target's text into another.
#[test]
fn each_target_has_fields_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let session = crate::app::preferences::session::Session::default();
    let mut e = Editor::with_context(&ctx, None, session, None);
    let store = Arc::new(MemoryStore::default());
    set_up(&mut e, dir.path(), "https://example.com", store);
    e.core
        .extensions
        .set_setting(S3, "name-2", "Backup".into())
        .unwrap();
    let offered = e.core.extensions.export_destinations();
    assert_eq!(offered.len(), 2);
    let fields = |e: &mut Editor, draw: &dyn Fn(&mut Editor, &mut egui::Ui)| {
        let mut output = ctx.run_ui(Default::default(), |ui| draw(e, ui));
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput)
            .map(|(id, _)| *id)
            .collect::<std::collections::HashSet<_>>()
    };
    let options =
        |destination| move |e: &mut Editor, ui: &mut egui::Ui| e.send_to_options(ui, destination);
    let first = fields(&mut e, &options(&offered[0]));
    let second = fields(&mut e, &options(&offered[1]));
    assert!(!first.is_empty() && first.is_disjoint(&second));

    e.extension_page.select(S3);
    let page = |e: &mut Editor, ui: &mut egui::Ui| e.extensions_page(ui);
    fields(&mut e, &page);
    let first = fields(&mut e, &page);
    e.core
        .extensions
        .set_setting(S3, "target", "2".into())
        .unwrap();
    fields(&mut e, &page);
    let second = fields(&mut e, &page);
    assert!(first.len() > 3, "{first:?}");
    let shared: Vec<_> = first.intersection(&second).collect();
    assert!(shared.is_empty(), "{shared:?}");
}

/// An export saved for a target that has lost its name isn't sent elsewhere.
#[test]
fn a_target_without_a_name_is_not_sent_to() -> anyhow::Result<()> {
    let (dir, mut e, ids, _) = editor()?;
    let data = dir.path().join("data");
    let store = Arc::new(MemoryStore::default());
    set_up(&mut e, &data, "http://127.0.0.1:9", store);
    let mut chosen = settings(&dir.path().join("out"));
    chosen.send_to = Some(format!("{BUCKET}-2"));
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope, chosen)?;
    let why = "Not sent: S3 target 2 has no name in S3 Upload's settings";
    assert!(e.core.messages.has_entry_with(why));
    Ok(())
}

#[test]
fn an_export_goes_to_the_bucket() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (endpoint, keys) = bucket();
    let data = dir.path().join("data");
    set_up(&mut e, &data, &endpoint, Arc::new(MemoryStore::default()));
    until(&mut e, "the key", secret_set);
    let mut chosen = settings(&dir.path().join("Our Wedding"));
    chosen.send_to = Some(BUCKET.into());
    let scope = e.export_scope_of(ids[..2].to_vec()).expect("photos");
    export(&mut e, scope, chosen)?;
    wait(&mut e, &ctx);
    let line = said(&mut e, &ctx, "Exported 2 of 2 · Sent");
    assert_eq!(line, "Exported 2 of 2 · Sent 2 files to S3");
    let detail = e.core.messages.entry_detail(&line).expect("where to");
    assert_eq!(detail, "Uploaded to photos/Our Wedding");
    let mut keys = keys.lock().unwrap().clone();
    keys.sort();
    assert_eq!(
        keys,
        ["/photos/Our%20Wedding/a.tif", "/photos/Our%20Wedding/b.tif"]
    );
    Ok(())
}

/// What an export says while the keychain hasn't answered.
const WAITS: &str = "Not sent: S3 Upload is still waiting for the system's credential store";

/// A key just typed goes with the next export only once it is saved.
/// A key read again (the extension's page opened, say) may have been replaced
/// meanwhile, by another window or `rawmakase extensions`: the export waits
/// for the read rather than taking the one this window had.
#[test]
fn a_key_being_read_again_is_waited_for() -> anyhow::Result<()> {
    let (dir, mut e, ids, _) = editor()?;
    let data = dir.path().join("data");
    let store = Arc::new(Locked::default());
    store.unlock();
    set_up(&mut e, &data, "http://127.0.0.1:9", store.clone());
    until(&mut e, "the key", secret_set);
    store.lock();
    e.core.extensions.reload();
    assert!(secret_set(&e));
    let mut chosen = settings(&dir.path().join("out"));
    chosen.send_to = Some(BUCKET.into());
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope, chosen)?;
    assert!(e.core.messages.has_entry_with(WAITS));
    store.unlock();
    Ok(())
}

#[test]
fn a_key_still_being_saved_is_waited_for() -> anyhow::Result<()> {
    let (dir, mut e, ids, _) = editor()?;
    let data = dir.path().join("data");
    let store = Arc::new(MemoryStore::default());
    set_up(&mut e, &data, "http://127.0.0.1:9", store);
    let mut chosen = settings(&dir.path().join("out"));
    chosen.send_to = Some(BUCKET.into());
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope, chosen)?;
    assert!(e.core.messages.has_entry_with(WAITS));
    Ok(())
}

/// While the keychain hasn't answered, the program would be told there is no
/// key, and the export would ask for one that is set. It says what it waits
/// for instead, and sends once the key is read.
#[test]
fn a_key_still_being_read_is_not_taken_for_a_missing_one() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (endpoint, keys) = bucket();
    let store = Arc::new(Locked::default());
    let data = dir.path().join("data");
    set_up(&mut e, &data, &endpoint, store.clone());
    until(&mut e, "the key to be saved", secret_set);
    // As at the next start, with the keychain locked.
    e.core.extensions.use_secret_store_for_tests(store.clone());
    let mut chosen = settings(&dir.path().join("out"));
    chosen.send_to = Some(BUCKET.into());
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope.clone(), chosen.clone())?;
    assert!(e.core.messages.has_entry_with(WAITS));
    wait(&mut e, &ctx);
    assert_eq!(listing(&dir.path().join("out")), ["a.tif"]);
    store.unlock();
    until(&mut e, "the key to be read", secret_set);
    chosen.existing = Existing::Unique;
    export(&mut e, scope, chosen)?;
    wait(&mut e, &ctx);
    said(&mut e, &ctx, "Exported a-2.tif · Sent 1 file to S3");
    assert_eq!(*keys.lock().unwrap(), ["/photos/out/a-2.tif"]);
    Ok(())
}

/// The extension's page in Preferences, as it comes and filled in, and what
/// the Export dialog asks for an export sent there.
#[test]
fn shots_of_s3() {
    for (name, filled) in [("s3-preferences", false), ("s3-preferences-filled", true)] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1100., 860.),
            move |e, _| {
                let endpoint = match filled {
                    true => "https://s3.eu-central-1.amazonaws.com",
                    false => "",
                };
                set_up(e, &data, endpoint, Arc::new(MemoryStore::default()));
                let host = &mut e.core.extensions;
                if filled {
                    let region = "eu-central-1".into();
                    host.set_setting(S3, "region", region).unwrap();
                    host.set_setting(S3, "name", "Client site".into()).unwrap();
                    until(e, "the key", secret_set);
                } else {
                    for id in ["bucket", "access-key"] {
                        host.set_setting(S3, id, "".into()).unwrap();
                    }
                    host.set_secret(S3, "secret-key", None).unwrap();
                    until(e, "no key", |e| !secret_set(e));
                }
                e.onboarding.visible = false;
                e.open_preferences(crate::app::preferences::Tab::Extensions);
                e.extension_page.select(S3);
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }
    for (name, chosen) in [
        ("s3-export-dialog", Some(BUCKET)),
        ("s3-export-dialog-nowhere", None),
        ("s3-export-dialog-gone", Some("dev.jane.gallery/web")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        crate::app::ui::shots::shot(
            name,
            egui::vec2(960., 760.),
            move |e, _| {
                let endpoint = "https://s3.eu-central-1.amazonaws.com";
                set_up(e, &data, endpoint, Arc::new(MemoryStore::default()));
                let host = &mut e.core.extensions;
                host.set_setting(S3, "name", "Client site".into()).unwrap();
                e.exports.draft = settings(std::path::Path::new("/Users/someone/Pictures/Web"));
                if let Some(key) = chosen {
                    e.exports.draft.send_to = Some(key.into());
                    let folder = [("folder".to_string(), serde_json::json!("Ola & Tomek"))];
                    let options = &mut e.exports.draft.send_to_options;
                    options.insert(BUCKET.into(), folder.into());
                }
                e.exports.dialog = true;
            },
            |e, ctx| e.export_windows(ctx),
        );
    }
    for (name, folder) in [("s3-send-to", ""), ("s3-send-to-filled", "Ola & Tomek")] {
        let manifest = rawmakase_extensions::Manifest::parse(include_str!(
            "../../../../extensions/s3/rawmakase-extension.toml"
        ))
        .unwrap();
        let declared = &manifest.export_destinations[0];
        let destination = crate::app::extensions::Destination {
            key: BUCKET.into(),
            name: declared.name.clone(),
            unavailable: None,
            options: declared.options.clone(),
        };
        let offered = [destination.clone()];
        crate::app::ui::shots::shot(
            name,
            egui::vec2(700., 270.),
            |e, _| {
                e.exports.draft.send_to = Some(BUCKET.into());
                let chosen = [("folder".to_string(), serde_json::json!(folder))];
                let options = &mut e.exports.draft.send_to_options;
                options.insert(BUCKET.into(), chosen.into());
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 668., |ui| {
                    super::super::dialog::send_to_row(ui, &mut e.exports.draft.send_to, &offered);
                    e.send_to_options(ui, &destination);
                });
            },
        );
    }
}
