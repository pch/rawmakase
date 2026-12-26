//! Extensions in the editor, with the example extension's program: this test
//! binary started again with [`PROGRAM`] set, running
//! `rawmakase_example::extension()` as a third party's program would. Each
//! test that needs a program starts one, or one per crash it counts; the
//! token and state tests start none.
mod command_input;

use super::targets::Proposing;
use super::{Host, Outcome, RunBy};
use crate::app::{Editor, Module};
use crate::catalog::PhotoId;
use eframe::egui;
use rawmakase_extensions::protocol::method::{ProposeSettings, Proposed, SettingsChange};
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use rawmakase_extensions::session::Launch;
use rawmakase_extensions::state::State;
use rawmakase_extensions::store::Store;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Set in the environment of the program the tests start.
const PROGRAM: &str = "RAWMAKASE_EXAMPLE_EXTENSION";
const ID: &str = "dev.rawmakase.example";

/// The example extension's program, when this binary is started as it; a
/// test that does nothing otherwise.
#[test]
fn example_program() {
    if std::env::var_os(PROGRAM).is_none() {
        return;
    }
    #[cfg(unix)]
    if let Ok(mode) = std::env::var(SENDS_A_HANDLE) {
        let channel: i32 = std::env::var(rawmakase_extensions::protocol::ENV_FD)
            .unwrap()
            .parse()
            .unwrap();
        if mode == "before-hello" {
            send_a_handle(channel);
            // Never answers `hello`, and keeps the channel open.
            std::thread::sleep(Duration::from_secs(120));
            std::process::exit(0);
        }
        // A copy of the channel taken before the SDK attaches it, which
        // closes the inherited descriptor.
        // SAFETY: duplicates a descriptor this program was started with.
        let channel = unsafe { libc::dup(channel) };
        assert!(channel >= 0);
        std::thread::spawn(move || {
            while !Path::new("send-handle").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            send_a_handle(channel);
            if mode == "then-exit" {
                std::process::exit(0);
            }
        });
    }
    let code = i32::from(rawmakase_example::extension().run().is_err());
    std::process::exit(code);
}

/// Set, with [`PROGRAM`], for an example program that sends the app a
/// descriptor, as no program may: `on-request` once `send-handle` appears in
/// its working folder; `then-exit` the same, then exits at once;
/// `before-hello` at once, then never answers `hello`.
#[cfg(unix)]
const SENDS_A_HANDLE: &str = "RAWMAKASE_EXAMPLE_SENDS_A_HANDLE";

/// Sends the app an event with a descriptor beside it: the session hangs the
/// program up. One `sendmsg` of a short line, which the SDK's writes don't
/// split.
#[cfg(unix)]
fn send_a_handle(channel: i32) {
    let line = b"{\"t\":\"event\",\"e\":\"noop\"}\n";
    // SAFETY: one sendmsg on the channel's descriptor, with an SCM_RIGHTS
    // control message holding a duplicate of stdin, all on this frame.
    unsafe {
        let fd = libc::dup(0);
        let payload = size_of::<i32>() as u32;
        let space = libc::CMSG_SPACE(payload) as usize;
        let mut control = vec![0u64; space.div_ceil(8)];
        let mut iov = libc::iovec {
            iov_base: line.as_ptr().cast_mut().cast(),
            iov_len: line.len(),
        };
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(payload) as _;
        libc::CMSG_DATA(cmsg).cast::<i32>().write_unaligned(fd);
        libc::sendmsg(channel, &msg, 0);
        libc::close(fd);
    }
}

fn example() -> Launch {
    Launch {
        program: std::env::current_exe().expect("the test binary"),
        args: [
            "app::extensions::tests::example_program",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(Into::into)
        .to_vec(),
        dir: PathBuf::new(),
        env: vec![(PROGRAM.into(), "1".into())],
        log: PathBuf::new(),
    }
}

/// A small PNG of `level` brightness, whatever `path` is named.
fn picture(path: &Path, level: u8) {
    image::RgbImage::from_fn(32, 24, |x, _| image::Rgb([level, level / 2, (x * 4) as u8]))
        .save_with_format(path, image::ImageFormat::Png)
        .unwrap();
}

struct Fixture {
    dir: tempfile::TempDir,
    editor: Editor,
    photos: Vec<(PhotoId, PathBuf)>,
    data: PathBuf,
    /// The example's developer folder: its working folder when it runs.
    folder: PathBuf,
}

/// An editor in the Library of a catalog of `names` (PNGs), with the
/// example extension loaded from a developer folder; requests time out after
/// `deadline`.
fn fixture_with(names: &[&str], deadline: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir).unwrap();
    for (i, name) in names.iter().enumerate() {
        picture(&photos_dir.join(name), 40 + 50 * i as u8);
    }
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)
        .unwrap()
        .add_folder(&photos_dir)
        .unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.set_raw_defaults(Arc::new(
        crate::raw_defaults::DevelopDefaults::with_presets(Default::default(), |_| None),
    ));
    let library = crate::app::library::Library::load(&catalog, ctx).unwrap();
    let photos = names
        .iter()
        .map(|name| {
            let p = library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == *name)
                .unwrap();
            (p.id, p.path.clone())
        })
        .collect();
    editor.set_library(library);
    editor.core.module = Module::Library;
    editor.onboarding.visible = false;
    let folder = dir.path().join("example");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(
        folder.join(rawmakase_extensions::protocol::manifest::FILE),
        include_str!("../../../extensions/example/rawmakase-extension.toml"),
    )
    .unwrap();
    let data = dir.path().join("data");
    Store::new(&data).add_developer(&folder).unwrap();
    editor.core.extensions = Host::start_for_tests(&data, example(), deadline);
    editor.sync_extension_commands();
    assert!(
        editor.core.extensions.get(ID).is_some(),
        "the example is loaded"
    );
    Fixture {
        dir,
        editor,
        photos,
        data,
        folder,
    }
}

fn fixture(names: &[&str]) -> Fixture {
    fixture_with(names, Duration::from_secs(30))
}

fn select(e: &mut Editor, ids: &[PhotoId]) {
    let library = e.core.library.as_mut().unwrap();
    library.select(ids.first().copied());
    if let Some(last) = ids.last().filter(|_| ids.len() > 1) {
        library.select_range_to(*last);
    }
    assert_eq!(library.selected_photos().len(), ids.len());
}

/// Polls the host until `done` holds for what came of it, or fails after
/// 20 s; returns every outcome.
fn pump(e: &mut Editor, what: &str, done: impl Fn(&Editor, &[Outcome]) -> bool) -> Vec<Outcome> {
    let until = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    let ctx = e.context.clone();
    loop {
        // A proposal's worker reports through the editor's events.
        e.events(&ctx);
        let (outcomes, _) = e.extensions_poll(Instant::now());
        all.extend(outcomes);
        if done(e, &all) {
            return all;
        }
        assert!(
            Instant::now() < until,
            "timed out waiting for {what}: {all:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The result of the first command titled `title` among `outcomes`.
fn result<'a>(outcomes: &'a [Outcome], title: &str) -> Option<&'a Result<Value, RemoteError>> {
    outcomes.iter().find_map(|o| match o {
        Outcome::Command {
            title: t, result, ..
        } if t == title => Some(result),
        _ => None,
    })
}

/// Runs command `command` and waits for its result.
fn run(e: &mut Editor, command: &str, title: &str) -> Result<Value, RemoteError> {
    e.run_extension_command(&format!("{ID}/{command}"), RunBy::Button)
        .unwrap();
    let outcomes = pump(e, title, |_, o| result(o, title).is_some());
    result(&outcomes, title).unwrap().clone()
}

/// Waits for a command's target, read on a worker, without polling the host:
/// the command is sent, and nothing it sends back is handled yet.
fn read_target(e: &mut Editor) {
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(20);
    while e.core.extensions.reading() {
        assert!(Instant::now() < until, "the target was never read");
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the program's command runs and says so in the status line: past
/// the point where a cancellation would stop it before it ran.
fn waiting(e: &Editor, _: &[Outcome]) -> bool {
    e.core.extensions.get(ID).unwrap().status.as_deref() == Some("Waiting")
}

fn exposure(e: &Editor, photo: &(PhotoId, PathBuf)) -> Option<f32> {
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .load_edit(photo.0, &photo.1)
        .unwrap()
        .map(|edit| edit.recipe.exposure)
}

fn proposal(token: &str, photo: PhotoId, exposure: f64) -> ProposeSettings {
    let mut settings = Map::new();
    settings.insert("exposure".into(), json!(exposure));
    ProposeSettings {
        op: 1,
        token: token.to_string(),
        changes: vec![SettingsChange {
            photo: photo.0,
            settings,
        }],
    }
}

/// A ticket no program's request has, for proposals a test makes itself.
const TICKET: u64 = u64::MAX;

/// Makes `proposal` as an admitted program's would be, and waits for its
/// worker, if it starts one; the reply.
fn propose_now(e: &mut Editor, proposal: ProposeSettings, name: &str) -> Proposed {
    match e.propose(proposal, name, TICKET, None) {
        Ok(Proposing::Done(proposed)) => proposed,
        Ok(Proposing::Started(_)) => {
            settle(e);
            let (_, reply) = e
                .core
                .extensions
                .finished
                .iter()
                .rev()
                .find(|(ticket, _)| *ticket == TICKET)
                .expect("the worker finished")
                .clone();
            serde_json::from_value(reply.unwrap()).unwrap()
        }
        Err(err) => panic!("refused whole: {err}"),
    }
}

/// Makes `proposal`, which is to be refused whole.
fn propose_refused(e: &mut Editor, proposal: ProposeSettings) -> RemoteError {
    match e.propose(proposal, "Test", TICKET, None) {
        Err(err) => err,
        Ok(_) => panic!("not refused"),
    }
}

fn refused(proposed: &Proposed) -> Vec<(i64, ErrorCode)> {
    proposed
        .refused
        .iter()
        .map(|r| (r.photo, r.code.clone()))
        .collect()
}

#[test]
fn a_command_runs_with_its_settings_its_panel_and_what_it_reads() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
    // A setting is written to extensions.json and reaches the running program.
    e.core
        .extensions
        .set_setting(ID, "step", json!(1.0))
        .unwrap();
    let state = State::read(&f.data).unwrap();
    assert_eq!(state.extensions[ID].settings["step"], json!(1.0));
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 1.0}))
    );
    // Run through the command layer, as `rawmakase control action` does.
    select(e, &[f.photos[1].0]);
    let ctx = e.context.clone();
    let action = crate::app::shell::commands::Command::new(
        crate::app::shell::commands::Operation::Extension(format!("{ID}/read")),
    );
    assert!(e.execute_command(action, &ctx).is_ok());
    let outcomes = pump(e, "the read", |_, o| result(o, "Read the Editor").is_some());
    let read = result(&outcomes, "Read the Editor")
        .unwrap()
        .clone()
        .unwrap();
    assert_eq!(read["selection"], json!([f.photos[1].0.0]));
    assert_eq!(read["open"], json!([]));
    assert!(read["parameters"].as_u64().unwrap() > 10);
    // The command layer lists it among its actions.
    let capabilities = crate::app::shell::commands::Command::new(
        crate::app::shell::commands::Operation::Capabilities,
    );
    let listed = serde_json::to_value(e.execute_command(capabilities, &ctx).unwrap()).unwrap();
    assert!(
        listed["actions"]
            .as_array()
            .unwrap()
            .contains(&json!(format!("{ID}/brighten")))
    );
    // The panel: drawn from the program's controls, a bad value answered with
    // its help.
    e.core.extensions.open_panel(ID, "note").unwrap();
    pump(e, "the panel", |e, _| {
        e.core
            .extensions
            .panel(ID, "note")
            .is_some_and(|p| !p.waiting && !p.controls.is_empty())
    });
    e.core
        .extensions
        .panel_changed(ID, "note", "text", json!("far too long a note"))
        .unwrap();
    pump(e, "the refusal", |e, _| {
        e.core
            .extensions
            .panel(ID, "note")
            .is_some_and(|p| !p.waiting && p.controls[0].help.is_some())
    });
    e.core
        .extensions
        .panel_changed(ID, "note", "text", json!("short"))
        .unwrap();
    pump(e, "the note", |e, _| {
        e.core.extensions.panel(ID, "note").is_some_and(|p| {
            !p.waiting
                && p.controls[0].help.is_none()
                && matches!(&p.controls[0].kind,
                    rawmakase_extensions::protocol::controls::ControlKind::Text { value, .. } if value == "short")
        })
    });
    // A change the program refuses counts as unsent again, so leaving the
    // page can send it once more.
    assert!(e.core.extensions.panel(ID, "note").unwrap().sent.is_empty());
    e.core
        .extensions
        .panel_changed(ID, "note", "nothing", json!("x"))
        .unwrap();
    assert_eq!(
        e.core
            .extensions
            .panel(ID, "note")
            .unwrap()
            .sent
            .get("nothing"),
        Some(&json!("x"))
    );
    pump(e, "the error", |e, _| {
        e.core
            .extensions
            .panel(ID, "note")
            .is_some_and(|p| !p.waiting && p.error.is_some())
    });
    assert!(e.core.extensions.panel(ID, "note").unwrap().sent.is_empty());
}

#[test]
fn a_proposal_applies_to_the_photos_still_as_read_and_refuses_the_rest() {
    let mut f = fixture(&["a.png", "b.png", "c.png"]);
    let e = &mut f.editor;
    let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
    select(e, &ids);
    // The target is read as the command starts; then another edit lands on c
    // and b's file is replaced, before the program proposes.
    e.run_extension_command(&format!("{ID}/brighten"), RunBy::Key)
        .unwrap();
    read_target(e);
    let library = e.core.library.as_mut().unwrap();
    library
        .edit_metadata(
            ids[2],
            crate::app::library::photo_metadata::Edit::Rating(3),
            false,
        )
        .unwrap();
    library.take_done();
    picture(&f.photos[1].1, 250);
    let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
    let proposed: Proposed =
        serde_json::from_value(result(&outcomes, "Brighten").unwrap().clone().unwrap()).unwrap();
    assert_eq!(proposed.applied, vec![ids[0].0]);
    assert_eq!(
        refused(&proposed),
        vec![
            (ids[1].0, ErrorCode::StaleTarget),
            (ids[2].0, ErrorCode::StaleTarget)
        ]
    );
    assert_eq!(exposure(e, &f.photos[0]), Some(0.5));
    assert_eq!(exposure(e, &f.photos[1]), None);
    assert_eq!(exposure(e, &f.photos[2]), None);
    // One History step, named after the command.
    let history = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .load_history(ids[0])
        .readable()
        .unwrap()
        .unwrap();
    assert_eq!(history.steps.len(), 1);
    assert_eq!(history.steps[0].name, "Brighten");
}

/// Holds the next read's worker before it starts, as [`hold`] does a
/// proposal's.
fn hold_read(e: &mut Editor) -> Arc<std::sync::Barrier> {
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let held = barrier.clone();
    e.read_hook = Some(Arc::new(move || {
        held.wait();
        held.wait();
    }));
    barrier
}

#[test]
fn a_photo_not_open_reads_as_develop_would_open_it() {
    let mut f = fixture(&["a.png", "b.png", "c.png"]);
    let e = &mut f.editor;
    let (a, b, c) = (
        f.photos[0].clone(),
        f.photos[1].clone(),
        f.photos[2].clone(),
    );
    let catalog = e
        .core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests();
    // b has only its Lightroom edit; c one that can't be read.
    for (photo, text) in [
        (&b, "s = { Exposure2012 = 0.25 }"),
        (&c, "s = { Exposure2012 = "),
    ] {
        catalog
            .db_for_tests()
            .execute(
                "UPDATE photos SET lightroom_develop=?1 WHERE id=?2",
                rusqlite::params![text, photo.0.0],
            )
            .unwrap();
    }
    let read = e.read_photos(&[a.0, b.0, c.0]).unwrap();
    let [unedited, lightroom, broken] = &read.photos[..] else {
        panic!("{read:?}")
    };
    // The unedited photo reads with the defaults it opens with, not as
    // nothing.
    assert_eq!(unedited.settings["exposure"], json!(0.0));
    assert!(unedited.error.is_none());
    assert_eq!(lightroom.settings["exposure"], json!(0.25));
    assert!(broken.error.is_some() && broken.settings.is_empty());
    // A proposal for the photo whose settings couldn't be read is refused.
    let proposed = propose_now(e, proposal(&read.token, c.0, 1.0), "Brighten");
    assert_eq!(refused(&proposed), vec![(c.0.0, ErrorCode::StaleTarget)]);
    // Open, the Lightroom photo reads the same.
    open(e, &b);
    let develop = e.read_open_photo().unwrap();
    assert_eq!(develop.photos[0].settings, lightroom.settings);
}

#[test]
fn a_programs_read_of_photos_not_open_runs_on_a_worker() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
    select(e, &ids);
    let barrier = hold_read(e);
    e.run_extension_command(&format!("{ID}/read"), RunBy::Button)
        .unwrap();
    // The program's read.selection waits for its worker; the UI goes on.
    pump(e, "the read", |e, _| e.core.extensions.proposing());
    barrier.wait();
    let (outcomes, _) = e.extensions_poll(Instant::now());
    assert!(result(&outcomes, "Read the Editor").is_none());
    barrier.wait();
    // The next read (the open photo, none) needs no worker.
    e.read_hook = None;
    let outcomes = pump(e, "the command", |_, o| {
        result(o, "Read the Editor").is_some()
    });
    let read = result(&outcomes, "Read the Editor")
        .unwrap()
        .clone()
        .unwrap();
    assert_eq!(read["selection"], json!([ids[0].0, ids[1].0]));
}

#[test]
fn a_command_whose_target_is_being_read_can_be_stopped() {
    #[derive(Debug)]
    enum Stop {
        Stopped,
        Disabled,
        Quitting,
    }
    for stop in [Stop::Stopped, Stop::Disabled, Stop::Quitting] {
        let mut f = fixture(&["a.png", "b.png"]);
        let e = &mut f.editor;
        let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
        select(e, &ids);
        let barrier = hold_read(e);
        e.run_extension_command(&format!("{ID}/brighten"), RunBy::Button)
            .unwrap();
        barrier.wait();
        // Running while its target is read, and said so.
        assert!(e.core.extensions.working(ID), "{stop:?}");
        assert_eq!(e.core.extensions.status(), vec!["Example: Brighten…"]);
        let stopped = match stop {
            Stop::Stopped => e.core.extensions.stop_work(ID),
            Stop::Disabled => e.core.extensions.set_enabled(ID, false).unwrap(),
            Stop::Quitting => {
                e.core.extensions.cancel_requests();
                Vec::new()
            }
        };
        if !matches!(stop, Stop::Quitting) {
            assert!(
                matches!(&stopped[..], [Outcome::Command { result: Err(_), .. }]),
                "{stop:?}: {stopped:?}"
            );
        }
        assert!(!e.core.extensions.working(ID), "{stop:?}");
        assert!(e.core.extensions.status().is_empty(), "{stop:?}");
        barrier.wait();
        // The read's report comes, and the command is never sent.
        let ctx = e.context.clone();
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            e.events(&ctx);
            let (outcomes, _) = e.extensions_poll(Instant::now());
            assert!(result(&outcomes, "Brighten").is_none(), "{stop:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!e.core.extensions.get(ID).unwrap().running(), "{stop:?}");
        assert_eq!(exposure(e, &f.photos[0]), None, "{stop:?}");
    }
}

#[test]
fn a_programs_read_on_a_worker_ends_with_its_session() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    select(e, &[f.photos[0].0]);
    let barrier = hold_read(e);
    e.run_extension_command(&format!("{ID}/read"), RunBy::Button)
        .unwrap();
    pump(e, "the read", |e, _| e.core.extensions.proposing());
    barrier.wait();
    e.set_extension_enabled(ID, false);
    assert!(!e.core.extensions.proposing());
    barrier.wait();
    // Its report finds no one to answer.
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        e.events(&ctx);
        e.extensions_poll(Instant::now());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!e.core.extensions.get(ID).unwrap().running());
}

#[test]
fn a_token_is_refused_whole_once_its_catalog_is_closed_switched_or_read_again() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let a = f.photos[0].0;
    let token = e.read_photos(&[a]).unwrap().token;
    // Another catalog open in its place.
    let other = f.dir.path().join("other.rawmakase");
    crate::catalog::Catalog::create(&other)
        .unwrap()
        .add_folder(f.photos[0].1.parent().unwrap())
        .unwrap();
    let first = e.core.library.take();
    e.set_library(crate::app::library::Library::load(&other, e.context.clone()).unwrap());
    let switched = propose_refused(e, proposal(&token, a, 1.0));
    assert_eq!(switched.code, ErrorCode::StaleTarget);
    // Closed.
    e.core.library = None;
    assert_eq!(
        propose_refused(e, proposal(&token, a, 1.0)).code,
        ErrorCode::StaleTarget
    );
    // The photos removed and added again (under new ids, though an older
    // release may give the same ones back): the catalog is read again, and the
    // token's generation is gone.
    e.core.library = first;
    let token = e.read_photos(&[a]).unwrap().token;
    let library = e.core.library.as_mut().unwrap();
    let folder = library.session.folders()[0].id;
    let catalog = library.session.catalog_mut_for_tests();
    catalog.remove_folders(&[folder]).unwrap();
    catalog.add_folder(f.photos[0].1.parent().unwrap()).unwrap();
    library.session.reload().unwrap();
    assert_eq!(
        propose_refused(e, proposal(&token, a, 1.0)).code,
        ErrorCode::StaleTarget
    );
    let again = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .photos()
        .unwrap()
        .into_iter()
        .find(|p| p.path == f.photos[0].1)
        .unwrap()
        .id;
    assert_ne!(again, a);
    assert_eq!(exposure(e, &(again, f.photos[0].1.clone())), None);
}

#[test]
fn a_photo_open_in_develop_is_checked_against_its_live_state() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let photo = f.photos[0].clone();
    // Two reads of its catalog row while it isn't open.
    let first = e.read_photos(&[photo.0]).unwrap().token;
    let second = e.read_photos(&[photo.0]).unwrap().token;
    // Opened with nothing unsaved: the first applies through Develop, as one
    // step.
    open(e, &photo);
    let proposed = propose_now(e, proposal(&first, photo.0, 0.7), "Brighten");
    assert_eq!(proposed.applied, vec![photo.0.0]);
    assert!((e.core.document.edit.recipe().exposure - 0.7).abs() < 1e-6);
    let steps = e.core.document.edit.history().steps().0;
    assert_eq!(steps.last().unwrap().name, "Brighten");
    // That change isn't saved yet: the second read no longer describes the
    // photo, and is refused.
    assert!(e.core.document.edit.save_state().needs_save());
    let proposed = propose_now(e, proposal(&second, photo.0, 1.0), "Brighten");
    assert_eq!(
        refused(&proposed),
        vec![(photo.0.0, ErrorCode::StaleTarget)]
    );
    // Read from Develop, then edited there: refused.
    let live = e.read_open_photo().unwrap().token;
    e.change_edit(None, |r| {
        r.contrast = 0.2;
    });
    let proposed = propose_now(e, proposal(&live, photo.0, 1.0), "Brighten");
    assert_eq!(
        refused(&proposed),
        vec![(photo.0.0, ErrorCode::StaleTarget)]
    );
    assert!((e.core.document.edit.recipe().exposure - 0.7).abs() < 1e-6);
    // Read from Develop and still as read: applied.
    let live = e.read_open_photo().unwrap().token;
    let proposed = propose_now(e, proposal(&live, photo.0, 0.9), "Brighten");
    assert_eq!(proposed.applied, vec![photo.0.0]);
    assert!((e.core.document.edit.recipe().exposure - 0.9).abs() < 1e-6);
}

/// Opens `photo` in Develop and waits until it has loaded.
fn open(e: &mut Editor, photo: &(PhotoId, PathBuf)) {
    let ctx = e.context.clone();
    e.core.module = Module::Develop;
    e.open_raw(photo.1.clone(), Some(photo.0));
    let until = Instant::now() + Duration::from_secs(30);
    while e.core.document.loading() || e.core.document.full().is_none() {
        assert!(Instant::now() < until, "the photo never opened");
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Saves an edit of `exposure` to `photo` in the catalog, as a photo edited
/// earlier has.
fn saved_edit(e: &mut Editor, photo: &(PhotoId, PathBuf), exposure: f32) {
    let recipe = crate::model::recipe::Recipe {
        exposure,
        ..Default::default()
    };
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .save_edit(
            photo.0,
            &photo.1,
            &crate::storage::Identity::read(&photo.1).unwrap(),
            &recipe,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
}

/// A read of the photo open in Develop, then a move to `next`.
fn read_then_leave(
    e: &mut Editor,
    next: &(PhotoId, PathBuf),
    before: impl FnOnce(&mut Editor),
) -> String {
    before(e);
    let token = e.read_open_photo().unwrap().token;
    open(e, next);
    token
}

#[test]
fn a_develop_read_of_a_protected_photo_is_refused_once_the_photo_is_left() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    saved_edit(e, &a, 0.3);
    open(e, &a);
    let token = read_then_leave(e, &b, |e| {
        e.core
            .document
            .edit
            .save_state_mut()
            .protect("its masks can't be read".into());
    });
    let proposed = propose_now(e, proposal(&token, a.0, 1.0), "Brighten");
    assert_eq!(refused(&proposed), vec![(a.0.0, ErrorCode::StaleTarget)]);
    assert_eq!(exposure(e, &a), Some(0.3));
}

#[test]
fn a_develop_read_of_settings_not_saved_is_refused_once_the_photo_is_left() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    saved_edit(e, &a, 0.3);
    open(e, &a);
    // Settings changed with no History step and nothing to save, as a gesture
    // that left none: the read sees settings the catalog doesn't hold.
    let token = read_then_leave(e, &b, |e| {
        e.core.document.edit.setup_mut().contrast = 40.;
        assert!(!e.core.document.edit.save_state().needs_save());
    });
    let proposed = propose_now(e, proposal(&token, a.0, 1.0), "Brighten");
    assert_eq!(refused(&proposed), vec![(a.0.0, ErrorCode::StaleTarget)]);
    assert_eq!(exposure(e, &a), Some(0.3));
}

#[test]
fn a_develop_read_that_matched_the_catalog_still_applies_once_the_photo_is_left() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    saved_edit(e, &a, 0.3);
    open(e, &a);
    let token = read_then_leave(e, &b, |_| {});
    let proposed = propose_now(e, proposal(&token, a.0, 1.0), "Brighten");
    assert_eq!(proposed.applied, vec![a.0.0], "{proposed:?}");
    assert_eq!(exposure(e, &a), Some(1.0));
}

/// Whether `token`'s first photo says Develop showed just what the catalog
/// holds when it was read.
#[cfg(unix)]
fn read_clean(token: &str) -> bool {
    let token: Value = serde_json::from_str(token).unwrap();
    token["photos"][0]["clean"] == json!(true)
}

#[cfg(unix)]
#[test]
fn reading_the_open_photo_reads_nothing_of_its_file() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let a = f.photos[0].clone();
    saved_edit(e, &a, 0.3);
    open(e, &a);
    assert!(read_clean(&e.read_open_photo().unwrap().token));
    // With its file unreadable, the open photo still reads, and as clean:
    // it is checked against what Develop read of the file when it opened.
    let mode = std::fs::metadata(&a.1).unwrap().permissions();
    std::fs::set_permissions(&a.1, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = std::fs::File::open(&a.1).is_err();
    let token = e.read_open_photo().unwrap().token;
    std::fs::set_permissions(&a.1, mode).unwrap();
    // Permissions don't bind a privileged user, as in CI's container: the
    // file was readable, so this says nothing.
    if !unreadable {
        return;
    }
    assert!(read_clean(&token));
    let proposed = propose_now(e, proposal(&token, a.0, 0.8), "Brighten");
    assert_eq!(proposed.applied, vec![a.0.0], "{proposed:?}");
}

/// The open photo whose load failed has no settings to give: Develop never
/// installed its edit. A read gives the load's error, from Develop's state
/// alone, without reading the file on the UI thread: a file under a RAW's name
/// would be read for its content, whole if it starts as a JPEG does.
#[test]
fn reading_an_open_photo_that_failed_to_load_gives_its_error_and_reads_no_file() {
    let mut f = fixture(&["a.CR2"]);
    let e = &mut f.editor;
    let a = f.photos[0].clone();
    std::fs::write(&a.1, b"not a photo at all, only some text").unwrap();
    let ctx = e.context.clone();
    e.core.module = Module::Develop;
    e.open_raw(a.1.clone(), Some(a.0));
    let until = Instant::now() + Duration::from_secs(30);
    while e.core.document.loading() {
        assert!(Instant::now() < until, "the load never ended");
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.document.metadata.is_none(), "the load failed");
    // The file is a photo now: a read that opened it would see one.
    picture(&a.1, 120);
    let read = e.read_open_photo().unwrap();
    let photo = &read.photos[0];
    assert!(photo.settings.is_empty(), "{:?}", photo.settings);
    let error = photo.error.as_deref().expect("the load's error");
    assert!(error.contains("not RAW"), "{error}");
    let proposed = propose_now(e, proposal(&read.token, a.0, 1.0), "Brighten");
    assert!(proposed.applied.is_empty(), "{proposed:?}");
}

/// A proposal of `settings` for `photo`.
fn proposal_of(token: &str, photo: PhotoId, settings: Value) -> ProposeSettings {
    ProposeSettings {
        op: 1,
        token: token.to_string(),
        changes: vec![SettingsChange {
            photo: photo.0,
            settings: settings.as_object().unwrap().clone(),
        }],
    }
}

#[test]
fn a_rendered_photos_temp_and_tint_read_and_apply_as_its_sliders_show_them() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    // A PNG keeps its white balance as relative Temp and Tint.
    let recipe = crate::model::recipe::Recipe {
        incremental_temperature: 25.,
        incremental_tint: -15.,
        ..Default::default()
    };
    for photo in [&a, &b] {
        let identity = crate::storage::Identity::read(&photo.1).unwrap();
        e.core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .save_edit(
                photo.0,
                &photo.1,
                &identity,
                &recipe,
                &Default::default(),
                crate::catalog::HistoryUpdate::Keep,
            )
            .unwrap();
    }
    let wb = |read: &rawmakase_extensions::protocol::method::Snapshot| {
        let s = &read.photos[0].settings;
        (s["temperature"].clone(), s["tint"].clone())
    };
    // Not open: read as the worker reads it.
    let read = e.read_photos(&[a.0]).unwrap();
    assert_eq!(wb(&read), (json!(25.0), json!(-15.0)));
    // Proposed back, it is what the photo's Temp slider moves.
    let proposed = propose_now(
        e,
        proposal_of(&read.token, a.0, json!({"temperature": 30.0})),
        "Warm",
    );
    assert_eq!(proposed.applied, vec![a.0.0], "{proposed:?}");
    let saved = |e: &Editor, photo: &(PhotoId, PathBuf)| {
        let library = e.core.library.as_ref().unwrap();
        let catalog = library.session.catalog();
        let r = catalog
            .load_edit(photo.0, &photo.1)
            .unwrap()
            .unwrap()
            .recipe;
        (r.incremental_temperature, r.incremental_tint)
    };
    assert_eq!(saved(e, &a), (30., -15.));
    // Open in Develop: the same.
    open(e, &b);
    let read = e.read_open_photo().unwrap();
    assert_eq!(wb(&read), (json!(25.0), json!(-15.0)));
    let proposed = propose_now(
        e,
        proposal_of(&read.token, b.0, json!({"tint": -5.0})),
        "Tint",
    );
    assert_eq!(proposed.applied, vec![b.0.0], "{proposed:?}");
    let r = e.core.document.edit.recipe();
    assert_eq!((r.incremental_temperature, r.incremental_tint), (25., -5.));
    let read = e.read_open_photo().unwrap();
    assert_eq!(wb(&read), (json!(25.0), json!(-5.0)));
}

#[test]
fn a_proposal_for_the_open_photo_and_others_is_one_undo() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let ctx = e.context.clone();
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    open(e, &a);
    select(e, &[a.0, b.0]);
    let token = e.read_selection().unwrap().token;
    let mut both = proposal(&token, a.0, 0.6);
    both.changes.extend(proposal(&token, b.0, 0.6).changes);
    let undos = e.core.undo_log.len().0;
    let proposed = propose_now(e, both, "Brighten");
    assert_eq!(proposed.applied, vec![a.0.0, b.0.0], "{proposed:?}");
    settle(e);
    assert!((e.core.document.edit.recipe().exposure - 0.6).abs() < 1e-6);
    assert_eq!(exposure(e, &b), Some(0.6));
    assert_eq!(
        e.core.undo_log.len().0,
        undos + 1,
        "one Undo for the proposal"
    );
    // One Undo takes back both photos.
    e.undo();
    settle(e);
    assert_eq!(e.core.document.catalog_photo, Some(a.0));
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(exposure(e, &b), None);
    let _ = ctx;
}

/// Steps Develop's Exposure up with its key (`=`), in a whole-window frame
/// as a person's key press is.
fn step_exposure(e: &mut Editor) {
    e.view.selected_setting = Some(crate::model::params::ParameterId::Exposure);
    crate::app::testing::press(e, egui::Key::Equals, egui::Modifiers::NONE);
}

#[test]
fn develop_takes_no_edit_while_a_proposal_with_the_open_photo_runs() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let (a, b) = (f.photos[0].clone(), f.photos[1].clone());
    open(e, &a);
    // The key edits Develop when nothing runs: the test reaches Exposure.
    step_exposure(e);
    let stepped = e.core.document.edit.recipe().exposure;
    assert!(stepped > 0., "the key reached Exposure");
    assert!(e.flush());
    // Brighten on both, the open photo among them: its worker holds, before
    // the batch window shows.
    let barrier = brighten_held(e, &[a.0, b.0]);
    assert!(e.core.activity.is_syncing());
    // Neither a key nor a control request edits the photo the worker is
    // about to write.
    step_exposure(e);
    assert_eq!(e.core.document.edit.recipe().exposure, stepped);
    let ctx = e.context.clone();
    let set =
        crate::app::shell::commands::Command::new(crate::app::shell::commands::Operation::Set(
            crate::app::shell::commands::Param::parse("exposure").unwrap(),
            3.0,
        ));
    assert_eq!(e.execute_command(set, &ctx).unwrap_err().code, "busy");
    assert_eq!(e.core.document.edit.recipe().exposure, stepped);
    assert!(!e.core.document.edit.save_state().needs_save());
    barrier.wait();
    let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
    assert!(result(&outcomes, "Brighten").unwrap().is_ok());
    settle(e);
    // What Develop shows is what was written.
    let written = stepped + 0.5;
    assert!((e.core.document.edit.recipe().exposure - written).abs() < 1e-4);
    assert!((exposure(e, &a).unwrap() - written).abs() < 1e-4);
}

/// Lets background work the editor waits for finish: a batch, and the photo
/// open in Develop loading again.
fn settle(e: &mut Editor) {
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        e.events(&ctx);
        let loaded = e.core.document.catalog_photo.is_none()
            || (!e.core.document.loading() && e.core.document.full().is_some());
        if !e.core.activity.is_busy() && loaded {
            return;
        }
        assert!(Instant::now() < until, "the editor never settled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Holds the next proposal's worker before it starts: the test waits on the
/// barrier once to know it is there, and once more to let it go.
fn hold(e: &mut Editor) -> Arc<std::sync::Barrier> {
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let held = barrier.clone();
    e.proposal_hook = Some(Arc::new(move || {
        held.wait();
        held.wait();
    }));
    barrier
}

/// Runs Brighten on `photos` until its proposal's worker is held.
fn brighten_held(e: &mut Editor, photos: &[PhotoId]) -> Arc<std::sync::Barrier> {
    select(e, photos);
    let barrier = hold(e);
    e.run_extension_command(&format!("{ID}/brighten"), RunBy::Button)
        .unwrap();
    pump(e, "the proposal", |e, _| e.core.extensions.proposing());
    barrier.wait();
    barrier
}

#[test]
fn a_proposal_for_photos_not_open_runs_on_a_worker_and_is_answered_when_it_is_done() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
    let barrier = brighten_held(e, &ids);
    // The UI thread goes on while the worker holds: the proposal is the
    // running batch, and its command waits for the answer.
    assert!(e.core.activity.is_syncing());
    let (outcomes, _) = e.extensions_poll(Instant::now());
    assert!(result(&outcomes, "Brighten").is_none());
    assert!(e.core.extensions.working(ID));
    assert_eq!(exposure(e, &f.photos[0]), None);
    let revision = |e: &Editor| e.core.library.as_ref().unwrap().session.query_revision();
    let before = revision(e);
    barrier.wait();
    let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
    let proposed: Proposed =
        serde_json::from_value(result(&outcomes, "Brighten").unwrap().clone().unwrap()).unwrap();
    assert_eq!(proposed.applied, vec![ids[0].0, ids[1].0]);
    // Issue 998: the session hears of the edits, so smart collections see them.
    assert!(revision(e) > before);
    assert!(!e.core.activity.is_busy());
    assert_eq!(exposure(e, &f.photos[0]), Some(0.5));
    assert_eq!(exposure(e, &f.photos[1]), Some(0.5));
}

#[test]
fn a_proposal_stopped_while_its_worker_runs_changes_no_photo() {
    #[derive(Debug)]
    enum Stop {
        Cancelled,
        Disabled,
        Quitting,
        BatchCancel,
        Panic,
    }
    for stop in [
        Stop::Cancelled,
        Stop::Disabled,
        Stop::Quitting,
        Stop::BatchCancel,
        Stop::Panic,
    ] {
        let mut f = fixture(&["a.png", "b.png"]);
        let e = &mut f.editor;
        let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
        if let Stop::Panic = stop {
            e.proposal_hook = Some(Arc::new(|| panic!("a test's panic")));
            select(e, &ids);
            e.run_extension_command(&format!("{ID}/brighten"), RunBy::Button)
                .unwrap();
        } else {
            let barrier = brighten_held(e, &ids);
            match stop {
                Stop::Cancelled => drop(e.core.extensions.stop_work(ID)),
                Stop::Disabled => e.set_extension_enabled(ID, false),
                Stop::Quitting => e.core.extensions.cancel_requests(),
                Stop::BatchCancel => assert!(e.core.activity.batch().unwrap().cancel()),
                Stop::Panic => unreachable!(),
            }
            barrier.wait();
        }
        settle(e);
        assert!(!e.core.activity.is_busy(), "{stop:?}");
        assert_eq!(exposure(e, &f.photos[0]), None, "{stop:?}");
        assert_eq!(exposure(e, &f.photos[1]), None, "{stop:?}");
        assert!(!e.core.extensions.proposing(), "{stop:?}");
        let expected = match stop {
            Stop::BatchCancel => Some(ErrorCode::Cancelled),
            Stop::Panic => Some(ErrorCode::Other("failed".into())),
            _ => None,
        };
        if let Some(code) = expected {
            let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
            assert_eq!(
                result(&outcomes, "Brighten")
                    .unwrap()
                    .as_ref()
                    .unwrap_err()
                    .code,
                code
            );
        }
    }
}

/// What the program said of its proposal's refusal, if it said it.
fn brighten_refused(outcomes: &[Outcome]) -> Option<String> {
    outcomes.iter().find_map(|o| match o {
        Outcome::Message { text, .. } if text.contains("brighten: ") => Some(text.clone()),
        _ => None,
    })
}

#[test]
fn a_proposal_whose_command_stops_while_its_worker_runs_is_answered_at_once() {
    for stopped in ["by the user", "by its deadline"] {
        let deadline = match stopped {
            "by the user" => Duration::from_secs(30),
            _ => Duration::from_millis(400),
        };
        let mut f = fixture_with(&["a.png", "b.png"], deadline);
        let e = &mut f.editor;
        let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
        let barrier = brighten_held(e, &ids);
        if stopped == "by the user" {
            drop(e.core.extensions.stop_work(ID));
        }
        // The worker still holds: the program is answered without waiting
        // for it, and goes on.
        let outcomes = pump(e, "the program's answer", |_, o| {
            brighten_refused(o).is_some()
        });
        assert!(
            brighten_refused(&outcomes)
                .unwrap()
                .ends_with("not_admitted"),
            "{stopped}: {outcomes:?}"
        );
        assert!(e.core.activity.is_syncing(), "{stopped}");
        barrier.wait();
        settle(e);
        assert_eq!(exposure(e, &f.photos[0]), None, "{stopped}");
        assert!(!e.core.extensions.proposing(), "{stopped}");
    }
}

#[test]
fn a_proposal_the_program_cancels_while_its_worker_runs_changes_no_photo() {
    let mut f = fixture(&["a.png", "b.png"]);
    let e = &mut f.editor;
    let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
    select(e, &ids);
    let barrier = hold(e);
    e.run_extension_command(&format!("{ID}/brighten-briefly"), RunBy::Button)
        .unwrap();
    pump(e, "the proposal", |e, _| e.core.extensions.proposing());
    barrier.wait();
    // The program stops waiting after 200 ms and cancels its proposal, while
    // its command runs on: the work is cancelled before it writes.
    let outcomes = pump(e, "the program to give up", |_, o| {
        brighten_refused(o).is_some()
    });
    assert!(brighten_refused(&outcomes).unwrap().ends_with("deadline"));
    pump(e, "the cancel", |e, _| !e.core.extensions.proposing());
    assert!(e.core.extensions.working(ID));
    assert!(
        e.core.activity.batch().unwrap().stage()
            == crate::app::library::sync::BatchStage::Cancelling
    );
    barrier.wait();
    settle(e);
    assert_eq!(exposure(e, &f.photos[0]), None);
    assert_eq!(exposure(e, &f.photos[1]), None);
    drop(e.core.extensions.stop_work(ID));
}

#[test]
fn a_proposal_past_its_deadline_when_it_comes_to_write_changes_no_photo() {
    let mut f = fixture_with(&["a.png"], Duration::from_millis(400));
    let e = &mut f.editor;
    let barrier = brighten_held(e, &[f.photos[0].0]);
    // Nothing polls the host meanwhile: the write itself sees the deadline.
    std::thread::sleep(Duration::from_millis(500));
    barrier.wait();
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(20);
    while e.core.activity.is_busy() {
        assert!(Instant::now() < until, "the proposal never finished");
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(exposure(e, &f.photos[0]), None);
    let (_, reply) = e.core.extensions.finished.last().unwrap();
    assert_eq!(reply.as_ref().unwrap_err().code, ErrorCode::NotAdmitted);
    let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
    assert!(result(&outcomes, "Brighten").unwrap().is_err());
}

#[test]
fn undoing_a_proposal_whose_photo_is_gone_names_the_command() {
    use crate::app::library::sync::{
        BatchChange, EditBefore, ProposedSettings, SyncCommand, Synced,
    };
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let path = f.photos[0].1.clone();
    let history = crate::catalog::SavedHistory {
        origin: Default::default(),
        steps: Vec::new(),
        applied: 0,
    };
    e.core
        .undo_log
        .push(crate::app::shell::undo::Command::Sync(Box::new(
            SyncCommand {
                sequence: crate::app::shell::undo::sequence(),
                change: BatchChange::Proposed(Box::new(ProposedSettings {
                    name: "Brighten".into(),
                    settings: Vec::new(),
                })),
                edits: vec![Synced {
                    id: PhotoId(9999),
                    path: path.clone(),
                    before: EditBefore::None {
                        starting: Box::default(),
                    },
                    after: Default::default(),
                    history: history.clone(),
                    history_before: history,
                    identity: crate::storage::Identity::read(&path).unwrap(),
                }],
            },
        )));
    e.undo();
    let line = e.core.messages.line().to_string();
    assert!(line.starts_with("Undo Brighten:"), "{line}");
}

#[test]
fn proposals_after_a_command_was_stopped_or_timed_out_change_nothing() {
    let mut f = fixture_with(&["a.png"], Duration::from_millis(400));
    let e = &mut f.editor;
    select(e, &[f.photos[0].0]);
    let late = |o: &[Outcome]| {
        o.iter().find_map(|o| match o {
            Outcome::Message { text, .. } if text.contains("late proposal") => Some(text.clone()),
            _ => None,
        })
    };
    // Stopped by the user.
    e.run_extension_command(&format!("{ID}/propose-late"), RunBy::Button)
        .unwrap();
    pump(e, "the command to run", waiting);
    let stopped = e.core.extensions.stop_work(ID);
    assert!(
        matches!(&stopped[..], [Outcome::Command { result: Err(err), .. }] if err.code == ErrorCode::Cancelled)
    );
    let outcomes = pump(e, "the late proposal", |_, o| late(o).is_some());
    assert!(
        late(&outcomes).unwrap().ends_with("not_admitted"),
        "{outcomes:?}"
    );
    assert_eq!(exposure(e, &f.photos[0]), None);
    // Past its deadline.
    e.run_extension_command(&format!("{ID}/propose-late"), RunBy::Button)
        .unwrap();
    let outcomes = pump(e, "the deadline", |_, o| {
        late(o).is_some() && result(o, "Propose After Cancellation").is_some()
    });
    assert!(
        late(&outcomes).unwrap().ends_with("not_admitted"),
        "{outcomes:?}"
    );
    assert_eq!(
        result(&outcomes, "Propose After Cancellation")
            .unwrap()
            .as_ref()
            .unwrap_err()
            .code,
        ErrorCode::Deadline
    );
    assert_eq!(exposure(e, &f.photos[0]), None);
}

/// An on-demand program is stopped once it has been idle for
/// [`super::IDLE_STOP`], counted from when its last request finished, not
/// from when it was sent: one that worked longer than that (a model's
/// download) stays running for the request that follows.
#[test]
fn an_on_demand_program_idles_from_when_its_work_ends() {
    let mut f = fixture_with(&["a.png"], Duration::from_secs(3600));
    let e = &mut f.editor;
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
    e.run_extension_command(&format!("{ID}/settings"), RunBy::Button)
        .unwrap();
    // Its answer is taken as if it had taken longer than the idle time.
    let late = Instant::now() + super::IDLE_STOP + Duration::from_secs(1);
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let (outcomes, _) = e.extensions_poll(late);
        if result(&outcomes, "Show Settings").is_some() {
            break;
        }
        assert!(Instant::now() < until, "no answer");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        e.core.extensions.get(ID).unwrap().running(),
        "stopped the moment its long request finished"
    );
    e.extensions_poll(late + super::IDLE_STOP);
    assert!(
        !e.core.extensions.get(ID).unwrap().running(),
        "never idled out"
    );
}

#[test]
fn disabling_an_extension_mid_request_stops_it_and_takes_its_commands_away() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let id = format!("{ID}/wait");
    e.run_extension_command(&id, RunBy::Button).unwrap();
    pump(e, "the command to run", waiting);
    // The status line says what the program says while it runs.
    let work = e.running_work();
    let entry = work.iter().find(|w| w.key == "extensions").unwrap();
    assert_eq!(entry.text, "Example: Waiting");
    let killer_count = e.core.extensions.killers.len();
    assert_eq!(killer_count, 1);
    e.set_extension_enabled(ID, false);
    let x = e.core.extensions.get(ID).unwrap();
    assert!(!x.enabled() && !x.running());
    assert!(!State::read(&f.data).unwrap().developer[ID].enabled);
    assert!(e.core.keymap.effective().command(&id).is_none());
    assert!(e.running_work().iter().all(|w| w.key != "extensions"));
    assert_eq!(
        e.run_extension_command(&id, RunBy::Key).unwrap_err().code,
        "unknown_action"
    );
    let until = Instant::now() + Duration::from_secs(10);
    while !e.core.extensions.all_ended() {
        assert!(Instant::now() < until, "the program outlived its extension");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_commands_keys_survive_its_extension_being_turned_off_and_on() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let id = format!("{ID}/settings");
    let chord = crate::app::shell::keymap::Chord::parse("Ctrl+Alt+S").unwrap();
    e.core.keymap.set(&id, &[chord]).unwrap();
    assert_eq!(
        e.core.keymap.effective().user_chords(&id),
        Some(&[chord][..])
    );
    e.set_extension_enabled(ID, false);
    assert_eq!(e.core.keymap.effective().user_chords(&id), None);
    assert!(e.core.keymap.unknown().contains(&id));
    e.set_extension_enabled(ID, true);
    assert_eq!(
        e.core.keymap.effective().user_chords(&id),
        Some(&[chord][..])
    );
    assert!(e.core.keymap.unknown().is_empty());
}

#[test]
fn an_extensions_key_that_another_command_has_is_a_conflict() {
    use crate::app::shell::keymap::{Chord, Effective, conflicts::clashes};
    let pick = crate::app::shell::commands::registry::bindings::PICK.defaults[0];
    let key = Chord::new(pick.keys[0], pick.mods);
    let dynamic = crate::app::shell::commands::registry::extension_command(
        "dev.test.keys/pick",
        "Pick it",
        Some(key),
    );
    let map = Effective::default().with_dynamic(vec![dynamic]);
    let found = clashes(&map, false);
    assert!(
        found.iter().any(|c| c.conflict
            && [c.a.command, c.b.command].contains(&"pick")
            && [c.a.command, c.b.command].contains(&"dev.test.keys/pick")),
        "no conflict between the extension's command and Pick"
    );
    // Interned once: asked again, the same command.
    assert!(std::ptr::eq(
        dynamic,
        crate::app::shell::commands::registry::extension_command(
            "dev.test.keys/pick",
            "Pick it",
            Some(key)
        )
    ));
}

#[test]
fn the_command_line_and_the_app_change_extensions_json_without_losing_each_other() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    // The command line turns it off while the app changes a setting.
    Store::new(&f.data).set_enabled(ID, false, &[]).unwrap();
    e.core
        .extensions
        .set_setting(ID, "step", json!(1.5))
        .unwrap();
    let state = State::read(&f.data).unwrap();
    assert!(!state.developer[ID].enabled);
    assert_eq!(state.extensions[ID].settings["step"], json!(1.5));
    // The page opening reads it again.
    e.extensions_page_opened();
    assert!(!e.core.extensions.get(ID).unwrap().enabled());
    // A file this RAWmakase won't write: nothing changes, here or there.
    std::fs::write(f.data.join("extensions.json"), r#"{"version": 99}"#).unwrap();
    assert!(
        e.core
            .extensions
            .set_setting(ID, "step", json!(0.25))
            .is_err()
    );
    assert_eq!(
        e.core.extensions.get(ID).unwrap().settings()["step"],
        json!(1.5)
    );
    assert!(e.core.extensions.set_enabled(ID, true).is_err());
    assert!(!e.core.extensions.get(ID).unwrap().enabled());
    assert_eq!(
        std::fs::read_to_string(f.data.join("extensions.json")).unwrap(),
        r#"{"version": 99}"#
    );
}

#[test]
fn a_package_file_is_shown_for_review_before_it_is_installed() {
    let mut f = fixture(&["a.png"]);
    let manifest = "[extension]\nid = \"dev.test.filed\"\nname = \"Filed\"\n\
                    version = \"1.0.0\"\nrawmakase = \">=0.1\"\napi = 1\n\
                    [access]\nnetwork = true\n";
    let parsed = rawmakase_extensions::Manifest::parse(manifest).unwrap();
    let package = f
        .dir
        .path()
        .join(rawmakase_extensions::package::file_name(&parsed, "any"));
    rawmakase_extensions::package::write(
        &package,
        &[(
            rawmakase_extensions::protocol::manifest::FILE.to_string(),
            manifest.as_bytes().to_vec(),
        )],
        None,
    )
    .unwrap();
    let e = &mut f.editor;
    let ctx = e.context.clone();
    let wait = |e: &mut Editor, what: &str| {
        let until = Instant::now() + Duration::from_secs(20);
        while e.extension_page.busy {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            e.events(&ctx);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    e.extension_done(super::Done::Chosen(
        super::PathTarget::Package,
        Some(package),
    ));
    wait(e, "the package to be read");
    // Read and offered, with its access: nothing is installed yet.
    let offer = e.extension_page.offer.take().expect("offered for review");
    assert!(
        matches!(&offer, super::page::Offered::File { manifest, .. } if manifest.access.network)
    );
    assert!(e.core.extensions.get("dev.test.filed").is_none());
    assert!(
        !State::read(&f.data)
            .unwrap()
            .extensions
            .contains_key("dev.test.filed")
    );
    // Confirmed, it is installed.
    e.install_offered(offer);
    wait(e, "the install");
    let installed = e.core.extensions.get("dev.test.filed").expect("installed");
    assert_eq!(installed.origin, super::Origin::Installed);
}

/// Writes `text` as the developer folder's manifest, `seconds` from now as
/// its modification time, so a reload sees it changed.
fn rewrite_manifest(f: &Fixture, text: &str, seconds: u64) {
    let path = f
        .folder
        .join(rawmakase_extensions::protocol::manifest::FILE);
    std::fs::write(&path, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn a_developer_folder_whose_manifest_breaks_stays_watched_and_says_why() {
    let mut f = fixture(&["a.png"]);
    let good = include_str!("../../../extensions/example/rawmakase-extension.toml");
    rewrite_manifest(&f, "[extension]\nid = \"broken", 2);
    let e = &mut f.editor;
    e.core.extensions.reload_changed_folders();
    e.sync_extension_commands();
    let broken = e.core.extensions.get(ID).expect("still listed");
    assert!(broken.problem.is_some(), "the page says why");
    assert!(
        e.run_extension_command(&format!("{ID}/settings"), RunBy::Button)
            .is_err()
    );
    // Fixed, it loads again with its commands.
    rewrite_manifest(&f, good, 4);
    let e = &mut f.editor;
    e.core.extensions.reload_changed_folders();
    e.sync_extension_commands();
    assert_eq!(e.core.extensions.get(ID).unwrap().problem, None);
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
}

#[test]
fn three_crashes_in_a_row_make_an_extension_failed_until_retry() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let crashed = |e: &Editor| !e.core.extensions.get(ID).unwrap().running();
    // Two crashes, then useful work: the count starts again.
    for _ in 0..2 {
        assert_eq!(
            run(e, "crash", "Crash").unwrap_err().code,
            ErrorCode::Exited
        );
        pump(e, "the crash", |e, _| crashed(e));
    }
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
    for _ in 0..2 {
        run(e, "crash", "Crash").unwrap_err();
        pump(e, "the crash", |e, _| crashed(e));
    }
    assert!(!e.core.extensions.get(ID).unwrap().failed);
    run(e, "crash", "Crash").unwrap_err();
    pump(e, "the crash", |e, _| crashed(e));
    let x = e.core.extensions.get(ID).unwrap();
    assert!(x.failed);
    assert!(
        e.run_extension_command(&format!("{ID}/settings"), RunBy::Button)
            .is_err()
    );
    e.core.extensions.retry(ID);
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
}

#[test]
fn starts_that_only_shake_hands_before_crashing_count_as_crashes() {
    let mut f = fixture(&["a.png"]);
    std::fs::write(f.folder.join("crash-on-event"), b"").unwrap();
    let e = &mut f.editor;
    for _ in 0..3 {
        // Started by a request that fails, which is no useful work; then an
        // event makes it exit.
        assert_eq!(
            run(e, "refuse", "Refuse").unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        e.core.extensions.broadcast(
            &rawmakase_extensions::protocol::method::AppEvent::SelectionChanged(Default::default()),
        );
        pump(e, "the crash", |e, _| {
            !e.core.extensions.get(ID).unwrap().running()
        });
    }
    assert!(e.core.extensions.get(ID).unwrap().failed);
}

#[test]
fn quitting_with_a_hung_program_ends_it_by_the_deadline() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    e.run_extension_command(&format!("{ID}/hang"), RunBy::Button)
        .unwrap();
    pump(e, "the program to hang", |e, _| {
        e.core.extensions.get(ID).unwrap().status.as_deref() == Some("Hanging")
    });
    let started = Instant::now();
    e.exit_within(Duration::from_millis(1500));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    let until = Instant::now() + Duration::from_secs(5);
    while !e.core.extensions.all_ended() {
        assert!(Instant::now() < until, "the hung program outlived quitting");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn quitting_after_the_deadline_has_passed_still_ends_the_program() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    e.run_extension_command(&format!("{ID}/hang"), RunBy::Button)
        .unwrap();
    pump(e, "the program to hang", |e, _| {
        e.core.extensions.get(ID).unwrap().status.as_deref() == Some("Hanging")
    });
    let started = Instant::now();
    e.exit_within(Duration::ZERO);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let until = Instant::now() + Duration::from_secs(5);
    while !e.core.extensions.all_ended() {
        assert!(Instant::now() < until, "the program outlived quitting");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A frame of the whole window given `events`; its accessibility tree.
fn window_frame(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600., 2400.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

/// Preferences open on Extensions: the list, or the page of the extension
/// selected.
fn extensions_page(e: &mut Editor) -> egui::accesskit::TreeUpdate {
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.open_preferences(crate::app::preferences::Tab::Extensions);
    window_frame(e, Vec::new());
    window_frame(e, Vec::new())
}

/// Clicks the first `label` from the top in `tree`, as a screen reader
/// would, so it needn't be scrolled into view.
fn click_first(e: &mut Editor, tree: &egui::accesskit::TreeUpdate, label: &str) {
    let (id, _) = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some(label))
        .min_by(|(_, a), (_, b)| {
            let y = |n: &egui::accesskit::Node| n.bounds().map_or(f64::MAX, |b| b.y0);
            y(a).total_cmp(&y(b))
        })
        .unwrap_or_else(|| panic!("{label} is shown"));
    window_frame(
        e,
        vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: *id,
                data: None,
            },
        )],
    );
}

#[test]
fn the_run_button_applies_a_proposal_for_the_open_photo() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let a = f.photos[0].clone();
    open(e, &a);
    select(e, &[a.0]);
    e.extension_page.select(ID);
    let tree = extensions_page(e);
    click_first(e, &tree, "Commands");
    let tree = window_frame(e, Vec::new());
    // Brighten is the example's first command, so its Run the topmost.
    click_first(e, &tree, "Run");
    let outcomes = pump(e, "Brighten", |_, o| result(o, "Brighten").is_some());
    let proposed: Proposed =
        serde_json::from_value(result(&outcomes, "Brighten").unwrap().clone().unwrap()).unwrap();
    assert_eq!(proposed.applied, vec![a.0.0], "{proposed:?}");
    assert!((e.core.document.edit.recipe().exposure - 0.5).abs() < 1e-6);
    assert!(!e.preferences.open, "Run shows the photo it changes");
}

/// Every bundled extension is released with the app, at its version: a
/// release that bumped the app but not a bundled manifest would list that
/// extension at the old version.
#[test]
fn every_bundled_extension_is_at_the_app_version() {
    assert!(!super::BUNDLED.is_empty());
    for text in super::BUNDLED {
        let manifest = rawmakase_extensions::Manifest::parse(text).expect("valid");
        assert_eq!(
            manifest.extension.version,
            super::app_version(),
            "{}",
            manifest.extension.id
        );
    }
}

/// MCP ships with the app: listed, enabled until `extensions.json` says
/// otherwise, at the app's version, and never uninstalled. Its program is
/// started by MCP clients, never by the app. Disabled, its adapter is refused,
/// in this session and the next.
#[test]
fn the_bundled_mcp_extension_is_listed_enabled_and_cannot_be_uninstalled() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start_for_tests(dir.path(), example(), Duration::from_secs(30));
    let mcp = host.get("rawmakase.mcp").expect("listed");
    assert_eq!(mcp.origin, super::Origin::Bundled);
    assert!(mcp.enabled());
    assert!(!mcp.manifest.runs_in_app());
    assert_eq!(mcp.manifest.extension.version, *host.app_version());
    assert!(host.adapter_enabled("rawmakase.mcp/mcp"));
    for other in [
        "rawmakase.mcp/midi",
        "rawmakase.mcp",
        "dev.rawmakase.example/mcp",
        "",
    ] {
        assert!(!host.adapter_enabled(other), "{other}");
    }
    assert!(host.uninstall("rawmakase.mcp").is_err());
    assert!(host.get("rawmakase.mcp").is_some());
    host.set_enabled("rawmakase.mcp", false).unwrap();
    assert!(!host.adapter_enabled("rawmakase.mcp/mcp"));
    let next = Host::start_for_tests(dir.path(), example(), Duration::from_secs(30));
    assert!(!next.get("rawmakase.mcp").unwrap().enabled());
    assert!(!next.adapter_enabled("rawmakase.mcp/mcp"));
}

/// A program the session hangs up (here, one that sent the app a
/// descriptor) goes through the same supervision as one that exits: what it
/// had pending fails once with `exited`, its busy state clears, it counts as
/// a crash, and three in a row make it Failed.
#[cfg(unix)]
#[test]
fn a_hung_program_counts_as_a_crash_and_clears_its_busy_state() {
    let mut f = fixture(&["a.png"]);
    let mut launch = example();
    launch
        .env
        .push((SENDS_A_HANDLE.into(), "on-request".into()));
    f.editor.core.extensions = Host::start_for_tests(&f.data, launch, Duration::from_secs(30));
    f.editor.sync_extension_commands();
    let e = &mut f.editor;
    e.run_extension_command(&format!("{ID}/hang"), RunBy::Button)
        .unwrap();
    pump(e, "the program to hang", |e, _| {
        e.core.extensions.get(ID).unwrap().status.as_deref() == Some("Hanging")
    });
    assert!(e.core.extensions.get(ID).unwrap().busy());
    std::fs::write(f.folder.join("send-handle"), b"").unwrap();
    let outcomes = pump(e, "the hang-up", |e, _| {
        !e.core.extensions.get(ID).unwrap().running()
    });
    let hangs: Vec<_> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Command { title, result, .. } if title == "Hang" => Some(result.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(hangs.len(), 1, "{outcomes:?}");
    assert_eq!(hangs[0].as_ref().unwrap_err().code, ErrorCode::Exited);
    let x = e.core.extensions.get(ID).unwrap();
    assert!(!x.busy());
    assert_eq!(x.crashes, 1);
    assert!(
        x.errors.iter().any(|m| m.contains("stopped responding")),
        "{:?}",
        x.errors
    );
    // Started again, it hangs up again at once: the third makes it Failed.
    for _ in 0..2 {
        assert_eq!(run(e, "hang", "Hang").unwrap_err().code, ErrorCode::Exited);
        pump(e, "the hang-up", |e, _| {
            !e.core.extensions.get(ID).unwrap().running()
        });
    }
    let x = e.core.extensions.get(ID).unwrap();
    assert!(x.failed);
    assert!(!x.busy());
}

/// Every session of an extension's program counts its buffers against the
/// extension's one ledger: after a crash and a restart, after a reload that
/// replaces the extension's entry with a changed manifest, and after it is
/// uninstalled and installed again.
#[test]
fn a_restarted_extension_keeps_its_ledger() {
    use rawmakase_extensions::shm::Buffers;
    let mut f = fixture(&["a.png"]);
    let ledger = f.editor.core.extensions.get(ID).unwrap().ledger.clone();
    // A lease the test holds, standing for an earlier program's.
    let mut held = Buffers::new(&ledger);
    held.output(16).unwrap();
    let counted = |e: &Editor| {
        let run = e.core.extensions.get(ID).unwrap().run.as_ref().unwrap();
        run.session.ledger().in_use()
    };
    let e = &mut f.editor;
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
    assert_eq!(counted(e), 16);
    run(e, "crash", "Crash").unwrap_err();
    pump(e, "the crash", |e, _| {
        !e.core.extensions.get(ID).unwrap().running()
    });
    run(e, "settings", "Show Settings").unwrap();
    assert_eq!(counted(e), 16, "the restart shares the ledger");

    let manifest = include_str!("../../../extensions/example/rawmakase-extension.toml");
    let changed = manifest.replacen("name = \"Example\"", "name = \"Example, renamed\"", 1);
    assert_ne!(changed, manifest);
    rewrite_manifest(&f, &changed, 2);
    let e = &mut f.editor;
    e.core.extensions.reload_changed_folders();
    e.sync_extension_commands();
    assert_eq!(
        e.core.extensions.get(ID).unwrap().name(),
        "Example, renamed"
    );
    assert!(
        !e.core.extensions.get(ID).unwrap().running(),
        "the entry was replaced"
    );
    run(e, "settings", "Show Settings").unwrap();
    assert_eq!(counted(e), 16, "the replaced entry keeps the ledger");

    // Uninstalled, its entry goes; installed again, the new entry's sessions
    // count against the same ledger.
    e.core.extensions.uninstall(ID).unwrap();
    assert!(e.core.extensions.get(ID).is_none());
    Store::new(&f.data).add_developer(&f.folder).unwrap();
    let e = &mut f.editor;
    e.core.extensions.reload();
    e.sync_extension_commands();
    run(e, "settings", "Show Settings").unwrap();
    assert_eq!(counted(e), 16, "the reinstalled extension keeps the ledger");
    drop(held);
    assert_eq!(counted(e), 0);
}

/// An editor whose example program sends the app a descriptor in `mode`.
#[cfg(unix)]
fn fixture_sending_a_handle(names: &[&str], mode: &str) -> Fixture {
    let mut f = fixture(names);
    let mut launch = example();
    launch.env.push((SENDS_A_HANDLE.into(), mode.into()));
    f.editor.core.extensions = Host::start_for_tests(&f.data, launch, Duration::from_secs(30));
    f.editor.sync_extension_commands();
    f
}

/// A program hung up before it answers `hello` fails its handshake and is
/// hung up in the same poll: that is one failed start, one crash, not two.
#[cfg(unix)]
#[test]
fn a_hang_before_the_handshake_counts_one_crash() {
    let mut f = fixture_sending_a_handle(&["a.png"], "before-hello");
    let e = &mut f.editor;
    assert_eq!(
        run(e, "settings", "Show Settings").unwrap_err().code,
        ErrorCode::Exited
    );
    pump(e, "the hang-up", |e, _| {
        !e.core.extensions.get(ID).unwrap().running()
    });
    let x = e.core.extensions.get(ID).unwrap();
    assert_eq!(x.crashes, 1, "{:?}", x.errors);
    assert!(!x.failed);
    assert!(!x.busy());
}

/// The program sends a descriptor and exits while a command's target is
/// being read: the session reports `Closed`, then `Hung`. The first ends the
/// run whole: the command fails once with `exited`, the read is dropped so it
/// never sends the command to a program started again, busy clears at once,
/// and one crash is counted.
#[cfg(unix)]
#[test]
fn a_program_gone_while_a_target_is_read_fails_the_command_once() {
    let mut f = fixture_sending_a_handle(&["a.png", "b.png"], "then-exit");
    let ids: Vec<PhotoId> = f.photos.iter().map(|p| p.0).collect();
    let e = &mut f.editor;
    assert_eq!(
        run(e, "settings", "Show Settings"),
        Ok(json!({"step": 0.5}))
    );
    std::fs::write(f.folder.join("send-handle"), b"").unwrap();
    // Gone, without the host hearing of it yet.
    let until = Instant::now() + Duration::from_secs(20);
    while !e
        .core
        .extensions
        .get(ID)
        .unwrap()
        .run
        .as_ref()
        .unwrap()
        .session
        .has_ended()
    {
        assert!(Instant::now() < until, "the program never exited");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(200));
    select(e, &ids);
    e.run_extension_command(&format!("{ID}/brighten"), RunBy::Key)
        .unwrap();
    assert!(e.core.extensions.reading(), "the target is being read");
    // The host alone, so the read stays unfinished.
    let (outcomes, _) = e.extensions_poll(Instant::now());
    let brightened = |outcomes: &[Outcome]| {
        outcomes
            .iter()
            .filter_map(|o| match o {
                Outcome::Command { title, result, .. } if title == "Brighten" => {
                    Some(result.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = brightened(&outcomes);
    assert_eq!(first.len(), 1, "{outcomes:?}");
    assert_eq!(first[0].as_ref().unwrap_err().code, ErrorCode::Exited);
    let x = e.core.extensions.get(ID).unwrap();
    assert!(!x.running());
    assert!(!x.busy(), "busy clears at once");
    assert!(!e.core.extensions.reading());
    assert_eq!(x.crashes, 1, "{:?}", x.errors);
    assert!(
        x.errors.iter().any(|m| m.contains("ended unexpectedly")),
        "Closed came first: {:?}",
        x.errors
    );
    // The read finishing later sends nothing, and starts nothing.
    let ctx = e.context.clone();
    let mut later = Vec::new();
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        e.events(&ctx);
        later.extend(e.extensions_poll(Instant::now()).0);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(brightened(&later).is_empty(), "{later:?}");
    assert!(!e.core.extensions.get(ID).unwrap().running());
}

fn escape(e: &mut Editor) {
    window_frame(
        e,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    window_frame(e, Vec::new());
}

/// The list is a table, not tabs: a row opens the extension's own page in
/// place of the list, and Escape, the back button or the Extensions crumb
/// return to it. Only Escape on the list closes Preferences.
#[test]
fn a_row_opens_its_extensions_page_and_escape_goes_back_to_the_list() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let tree = extensions_page(e);
    assert_eq!(e.extension_page.opened(), None, "the list shows first");
    let name = e.core.extensions.get(ID).unwrap().name().to_string();
    click_first(e, &tree, &name);
    assert_eq!(e.extension_page.opened(), Some(ID));
    let tree = window_frame(e, Vec::new());
    // Its page shows its tabs, not the other extensions.
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Commands"))
    );
    assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("MIDI")));
    escape(e);
    assert_eq!(e.extension_page.opened(), None, "Escape goes back");
    assert!(e.preferences.open, "and doesn't close Preferences");
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, &name);
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Back · Esc");
    assert_eq!(e.extension_page.opened(), None, "the back button goes back");
    escape(e);
    assert!(!e.preferences.open, "Escape on the list closes Preferences");
}

/// A row's switch turns its extension off and on without opening its page.
#[test]
fn a_rows_switch_turns_the_extension_off_without_opening_it() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let tree = extensions_page(e);
    let name = e.core.extensions.get(ID).unwrap().name().to_string();
    let label = format!("Enable {name}");
    click_first(e, &tree, &label);
    assert!(!e.core.extensions.get(ID).unwrap().enabled());
    assert_eq!(e.extension_page.opened(), None);
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, &label);
    assert!(e.core.extensions.get(ID).unwrap().enabled());
    assert_eq!(e.extension_page.opened(), None);
}

/// An extension's page closes once the extension is gone.
#[test]
fn a_page_whose_extension_is_gone_shows_the_list() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    e.extension_page.select("dev.test.missing");
    extensions_page(e);
    assert_eq!(e.extension_page.opened(), None);
}

/// Uninstall asks first: Cancel keeps the extension, Uninstall removes it
/// and leaves its page for the list.
#[test]
fn uninstall_asks_before_it_removes_the_extension() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    e.extension_page.select(ID);
    let tree = extensions_page(e);
    click_first(e, &tree, "About");
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Uninstall…");
    // The dialog's first frame only measures it.
    window_frame(e, Vec::new());
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Cancel");
    window_frame(e, Vec::new());
    assert!(e.core.extensions.get(ID).is_some(), "Cancel keeps it");
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Uninstall…");
    // The dialog's first frame only measures it.
    window_frame(e, Vec::new());
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Uninstall");
    window_frame(e, Vec::new());
    assert!(e.core.extensions.get(ID).is_none(), "Uninstall removes it");
    assert_eq!(e.extension_page.opened(), None);
    assert!(e.preferences.open);
}

/// Turning an extension off and on again from its own page leaves its panel
/// ready to open, not saying it is off: the page reads the switch's change
/// before it draws the panel, and turning it on forgets a panel that failed
/// while it was off.
#[test]
fn a_panel_opens_after_its_extension_is_turned_off_and_on_from_its_page() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    e.extension_page.select(ID);
    let tree = extensions_page(e);
    let name = e.core.extensions.get(ID).unwrap().name().to_string();
    let label = format!("Enable {name}");
    click_first(e, &tree, &label);
    assert!(!e.core.extensions.get(ID).unwrap().enabled());
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, &label);
    assert!(e.core.extensions.get(ID).unwrap().enabled());
    window_frame(e, Vec::new());
    let error = e
        .core
        .extensions
        .panel(ID, "note")
        .and_then(|v| v.error.clone());
    assert!(
        error
            .as_deref()
            .is_none_or(|why| !why.contains("is disabled")),
        "{error:?}"
    );
}

/// What couldn't be loaded is said on the page, in full, not in the status
/// line.
#[test]
fn an_extension_that_cant_be_read_is_listed_on_the_page() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    let store = e.core.extensions.store().cloned().unwrap();
    let dir = store.version_dir("dev.test.broken", "1.0.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(rawmakase_extensions::protocol::manifest::FILE),
        "[extension]\nid = \"dev.test.broken\"\nname = \"Broken\"\n\
         version = \"1.0.0\"\nrawmakase = \">=0.1\"\napi = 1\n\
         [[retouch-generator]]\nid = \"r\"\n",
    )
    .unwrap();
    State::update(store.data_dir(), |state| {
        let entry = state
            .extensions
            .entry("dev.test.broken".into())
            .or_default();
        entry.active = Some("1.0.0".into());
        entry.installed = vec!["1.0.0".into()];
        Ok(())
    })
    .unwrap();
    extensions_page(e);
    assert!(
        e.extension_page
            .problems()
            .iter()
            .any(|p| p.contains("dev.test.broken") && p.contains("retouch-generator")),
        "{:?}",
        e.extension_page.problems()
    );
    assert!(
        e.core.messages.line().is_empty() || !e.core.messages.line().contains("retouch-generator"),
        "not cut short in the status line"
    );
}

/// MCP's clients reach the editor through local access, so its page has it
/// as its settings, and its row says it can't run while local access is off.
#[test]
fn mcps_page_has_local_access_and_its_row_says_when_clients_cant_connect() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    assert_eq!(
        e.local_access(),
        crate::app::shell::automation::LocalAccess::Off
    );
    assert_eq!(e.extension_status("rawmakase.mcp"), "Can't run");
    e.extension_page.select("rawmakase.mcp");
    let tree = extensions_page(e);
    for label in ["Settings", "About", "Allow local scripts and applications"] {
        assert!(
            tree.nodes.iter().any(|(_, n)| n.label() == Some(label)),
            "{label} is shown"
        );
    }
}

/// The text fields on an extension's page, under its Settings tab, from the
/// top: Preferences shows over the window's own fields.
fn page_fields(tree: &egui::accesskit::TreeUpdate) -> Vec<egui::accesskit::NodeId> {
    let settings = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Settings"))
        .and_then(|(_, n)| n.bounds())
        .expect("the Settings tab");
    let done_right = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Done"))
        .and_then(|(_, n)| n.bounds())
        .map_or(f64::MAX, |b| b.x1);
    let mut fields: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(id, n)| {
            (n.role() == egui::accesskit::Role::TextInput).then_some(())?;
            let b = n.bounds()?;
            (b.y0 > settings.y1 && b.x0 >= settings.x0 && b.x1 <= done_right).then_some((*id, b.y0))
        })
        .collect();
    fields.sort_by(|a, b| a.1.total_cmp(&b.1));
    fields.into_iter().map(|(id, _)| id).collect()
}

/// Focuses `field` and types `text` into it.
fn type_into(e: &mut Editor, field: egui::accesskit::NodeId, text: &str) {
    window_frame(
        e,
        vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Focus,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: field,
                data: None,
            },
        )],
    );
    window_frame(e, vec![egui::Event::Text(text.into())]);
}

/// A text field commits when it loses focus, which it hears a frame later;
/// leaving its tab or the page before then commits what was typed rather
/// than dropping it: a setting's text, and a panel's.
#[test]
fn text_typed_then_left_for_another_tab_or_the_list_is_saved() {
    let mut f = fixture(&["a.png"]);
    let good = include_str!("../../../extensions/example/rawmakase-extension.toml");
    rewrite_manifest(
        &f,
        &format!(
            "{good}\n[[setting]]\nid = \"label\"\nname = \"Label\"\ncontrol = \"text\"\n\
             default = \"\"\n"
        ),
        2,
    );
    let e = &mut f.editor;
    e.core.extensions.reload_changed_folders();
    e.sync_extension_commands();
    e.extension_page.select(ID);
    let tree = extensions_page(e);
    // The settings are over the panels.
    type_into(e, page_fields(&tree)[0], "hello");
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "About");
    window_frame(e, Vec::new());
    assert_eq!(
        e.core.extensions.get(ID).unwrap().settings()["label"],
        json!("hello")
    );

    // The panel's note, left with Escape for the list.
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Settings");
    pump(e, "the note panel", |e, _| {
        e.core
            .extensions
            .panel(ID, "note")
            .is_some_and(|p| !p.controls.is_empty())
    });
    window_frame(e, Vec::new());
    let tree = window_frame(e, Vec::new());
    let fields = page_fields(&tree);
    assert_eq!(fields.len(), 2, "the setting's and the note's");
    type_into(e, fields[1], "memo");
    escape(e);
    assert_eq!(e.extension_page.opened(), None);
    pump(e, "the note", |e, _| {
        e.core.extensions.panel(ID, "note").is_some_and(|p| {
            p.controls.iter().any(|c| {
                matches!(&c.kind, rawmakase_extensions::protocol::controls::ControlKind::Text { value, .. } if value == "memo")
            })
        })
    });
}

/// A setting typed and left whose save fails keeps what was typed: the page
/// shows it again, and the setting stays as it was.
#[test]
fn text_whose_save_fails_is_kept_as_typed() {
    let mut f = fixture(&["a.png"]);
    let good = include_str!("../../../extensions/example/rawmakase-extension.toml");
    rewrite_manifest(
        &f,
        &format!(
            "{good}\n[[setting]]\nid = \"label\"\nname = \"Label\"\ncontrol = \"text\"\n\
             default = \"\"\n"
        ),
        2,
    );
    let e = &mut f.editor;
    e.core.extensions.reload_changed_folders();
    e.sync_extension_commands();
    e.extension_page.select(ID);
    let tree = extensions_page(e);
    // A file this RAWmakase won't write.
    std::fs::write(f.data.join("extensions.json"), r#"{"version": 99}"#).unwrap();
    type_into(e, page_fields(&tree)[0], "hello");
    // Enter commits it as the field lets go: the save fails, and the field
    // still shows what was typed.
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    window_frame(e, vec![enter(true), enter(false)]);
    window_frame(e, Vec::new());
    let tree = window_frame(e, Vec::new());
    let field = page_fields(&tree)[0];
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == field).unwrap();
    assert_eq!(node.value(), Some("hello"));
    assert_eq!(
        e.core.extensions.get(ID).unwrap().settings()["label"],
        json!("")
    );
    // And so does leaving the tab and coming back.
    click_first(e, &tree, "About");
    window_frame(e, Vec::new());
    assert_eq!(
        e.core.extensions.get(ID).unwrap().settings()["label"],
        json!("")
    );
    let tree = window_frame(e, Vec::new());
    click_first(e, &tree, "Settings");
    window_frame(e, Vec::new());
    let tree = window_frame(e, Vec::new());
    let field = page_fields(&tree)[0];
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == field).unwrap();
    assert_eq!(node.value(), Some("hello"));
}

#[test]
fn a_listed_extension_from_its_own_repository_is_official_and_any_other_copy_is_not() {
    use rawmakase_extensions::github;
    use rawmakase_extensions::state::Source;
    let mut f = fixture(&["a.png"]);
    let (id, repository) = github::OFFICIAL[0];
    // Every extension Preferences offers to install is an official one.
    for available in super::AVAILABLE {
        assert!(github::official(available.id, available.repository));
    }
    let manifest = format!(
        "[extension]\nid = \"{id}\"\nname = \"Listed\"\nversion = \"1.0.0\"\n\
         rawmakase = \">=0.1\"\napi = 1\n"
    );
    let parsed = rawmakase_extensions::Manifest::parse(&manifest).unwrap();
    let package = f
        .dir
        .path()
        .join(rawmakase_extensions::package::file_name(&parsed, "any"));
    rawmakase_extensions::package::write(
        &package,
        &[(
            rawmakase_extensions::protocol::manifest::FILE.to_string(),
            manifest.into_bytes(),
        )],
        None,
    )
    .unwrap();
    let app = f.editor.core.extensions.app_version().clone();
    let store = f.editor.core.extensions.store().cloned().unwrap();
    let mut badge_from = |source: Source| {
        let _ = store.remove(id);
        store.install(&package, &source, &app).unwrap();
        f.editor.core.extensions.reload();
        super::page::badge(f.editor.core.extensions.get(id).expect("installed"))
    };
    assert_eq!(
        badge_from(Source::Github {
            repository: repository.to_string()
        }),
        ("Official", false)
    );
    // The same id from a fork, or from a file, can't claim it.
    assert_eq!(
        badge_from(Source::Github {
            repository: "https://github.com/someone/fork".into()
        }),
        ("Not reviewed", true)
    );
    assert_eq!(
        badge_from(Source::File {
            path: package.clone()
        }),
        ("Not reviewed", true)
    );
}

#[test]
fn setting_change_during_handshake_reaches_the_program() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    // Start the program by queueing a command; before polling, its handshake is
    // still Handshake::Waiting (hello sent, reply not yet read).
    e.run_extension_command(&format!("{ID}/settings"), RunBy::Button)
        .unwrap();
    let idx = e.core.extensions.index(ID).unwrap();
    assert!(
        e.core.extensions.extensions[idx].run.is_some()
            && e.core.extensions.extensions[idx].ready_session().is_none(),
        "extension should be in Handshake::Waiting right after spawn"
    );
    // Change a non-secret setting while waiting for hello's reply.
    e.core
        .extensions
        .set_setting(ID, "step", json!(1.25))
        .unwrap();
    // Wait for the queued command to complete; the program should have received
    // the setting-changed event queued right after hello.
    let outcomes = pump(e, "settings after handshake", |_, o| {
        result(o, "Show Settings").is_some()
    });
    let first = result(&outcomes, "Show Settings").unwrap().clone();
    assert_eq!(first, Ok(json!({"step": 1.25})));
}

fn sample_registry() -> rawmakase_extensions::registry::Registry {
    let target = rawmakase_extensions::current_target();
    rawmakase_extensions::registry::Registry {
        schema: rawmakase_extensions::registry::SCHEMA,
        generated_at: Some("2026-12-16T10:00:00Z".into()),
        extensions: vec![
            rawmakase_extensions::registry::Entry {
                id: "pro.stanczak.web-gallery".into(),
                name: "Web Gallery".into(),
                summary: "Client photo galleries straight from a RAWmakase export: cover, \
                          masonry grid, lightbox and favorites."
                    .into(),
                author: "boredmarcin".into(),
                repository: "https://github.com/boredmarcin/rawmakase-gallery".into(),
                license: Some("MIT".into()),
                contributions: vec!["export-destination".into()],
                releases: vec![rawmakase_extensions::registry::Release {
                    version: "0.5.0".into(),
                    rawmakase: ">=0.9".into(),
                    api: Some(4),
                    targets: vec![target.clone()],
                }],
            },
            rawmakase_extensions::registry::Entry {
                id: "dev.community.tether-watch".into(),
                name: "Studio Tether & Watched Folder Helper With a Notably Long Name".into(),
                summary: "Imports arriving camera captures from a watched folder into the open \
                          catalog automatically."
                    .into(),
                author: "studio-tools".into(),
                repository: "https://github.com/studio-tools/rawmakase-tether".into(),
                license: Some("Apache-2.0".into()),
                contributions: vec!["source".into(), "command".into()],
                releases: vec![rawmakase_extensions::registry::Release {
                    version: "1.2.0".into(),
                    rawmakase: ">=99.0".into(),
                    api: Some(4),
                    targets: vec![target],
                }],
            },
        ],
    }
}

fn node_texts(tree: &egui::accesskit::TreeUpdate) -> Vec<&str> {
    tree.nodes
        .iter()
        .filter_map(|(_, n)| n.label().or_else(|| n.value()))
        .collect()
}

fn node_y0(tree: &egui::accesskit::TreeUpdate, text: &str) -> f64 {
    tree.nodes
        .iter()
        .find_map(|(_, n)| {
            (n.label() == Some(text) || n.value() == Some(text))
                .then(|| n.bounds().map(|b| b.y0))
                .flatten()
        })
        .unwrap_or_else(|| panic!("{text} not found in AccessKit tree"))
}

#[test]
fn installed_and_browse_tabs_split_official_and_unofficial_and_align_controls() {
    let mut f = fixture(&["a.png"]);
    let e = &mut f.editor;
    // Installed tab: Official (bundled) appears above Unofficial (example).
    let tree = extensions_page(e);
    assert_eq!(
        e.extension_page.tab(),
        super::page::ExtensionsTab::Installed
    );
    let texts = node_texts(&tree);
    assert!(texts.contains(&"Installed"), "{texts:?}");
    assert!(texts.contains(&"Browse"), "{texts:?}");
    assert!(
        node_y0(&tree, "MIDI") < node_y0(&tree, "Example"),
        "Official extensions appear above Unofficial ones"
    );

    // Browse tab: pre-populate registry so the test makes no network calls.
    e.extension_page
        .set_registry(super::page::RegistryState::Loaded(
            rawmakase_extensions::registry::Loaded {
                registry: sample_registry(),
                offline_reason: None,
            },
        ));
    e.extension_page.show_browse();
    let tree = window_frame(e, Vec::new());
    let texts = node_texts(&tree);
    assert!(texts.contains(&"AI Retouch"), "{texts:?}");
    assert!(texts.contains(&"Web Gallery"), "{texts:?}");
    assert!(
        node_y0(&tree, "AI Retouch") < node_y0(&tree, "Web Gallery"),
        "Official section appears above Unofficial section in Browse"
    );
    assert!(
        texts
            .iter()
            .any(|l| l.contains("Requires RAWmakase >=99.0")),
        "disabled install reason must be stated inline: {texts:?}"
    );

    // Search field and contribution filter dropdown share height and vertical middle.
    let filter_bounds = tree
        .nodes
        .iter()
        .find_map(|(_, n)| {
            (n.label() == Some("Extension type"))
                .then(|| n.bounds())
                .flatten()
        })
        .expect("extension type dropdown");
    let search_bounds = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            (n.role() == egui::accesskit::Role::TextInput)
                .then(|| n.bounds())
                .flatten()
        })
        .min_by(|a, b| {
            let da = ((a.y0 + a.y1) / 2. - (filter_bounds.y0 + filter_bounds.y1) / 2.).abs();
            let db = ((b.y0 + b.y1) / 2. - (filter_bounds.y0 + filter_bounds.y1) / 2.).abs();
            da.total_cmp(&db)
        })
        .expect("search text input");
    let search_mid = (search_bounds.y0 + search_bounds.y1) / 2.;
    let filter_mid = (filter_bounds.y0 + filter_bounds.y1) / 2.;
    let search_h = search_bounds.y1 - search_bounds.y0;
    let filter_h = filter_bounds.y1 - filter_bounds.y0;
    assert!(
        (search_mid - filter_mid).abs() <= 1.0,
        "search mid {search_mid} vs filter mid {filter_mid}"
    );
    assert!(
        (search_h - filter_h).abs() <= 1.0,
        "search height {search_h} vs filter height {filter_h}"
    );
    // Trailing Install buttons align with the filter dropdown's right edge.
    let install_right_edges: Vec<f64> = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            (n.label() == Some("Install…"))
                .then(|| n.bounds().map(|b| b.x1))
                .flatten()
        })
        .collect();
    assert!(install_right_edges.len() >= 2, "{install_right_edges:?}");
    for edge in &install_right_edges {
        assert!(
            (*edge - filter_bounds.x1).abs() <= 2.0,
            "Install right edge {edge} vs filter right edge {}",
            filter_bounds.x1
        );
    }

    // Filtering by search narrows the unofficial list.
    e.extension_page.set_search("gallery");
    let tree = window_frame(e, Vec::new());
    let texts = node_texts(&tree);
    assert!(texts.contains(&"Web Gallery"));
    assert!(
        !texts.iter().any(|l| l.contains("Studio Tether")),
        "non-matching extension hidden: {texts:?}"
    );

    // Filtering by contribution type works too.
    e.extension_page.set_search("");
    e.extension_page
        .set_kind_filter(Some("export-destination".into()));
    let tree = window_frame(e, Vec::new());
    let texts = node_texts(&tree);
    assert!(texts.contains(&"Web Gallery"));
    assert!(!texts.iter().any(|l| l.contains("Studio Tether")));
}

/// Visual shots of Preferences > Extensions (Installed Official/Unofficial
/// split and Browse states), for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_extensions_registry() {
    use rawmakase_extensions::registry::{Entry, Loaded, Registry, Release};
    let dir = tempfile::tempdir().unwrap();
    let example_dir = dir.path().join("example");
    std::fs::create_dir_all(&example_dir).unwrap();
    std::fs::write(
        example_dir.join(rawmakase_extensions::protocol::manifest::FILE),
        "[extension]\nid = \"pro.stanczak.installed-demo\"\nname = \"Installed Community Tool\"\n\
         version = \"0.3.0\"\nrawmakase = \">=0.1\"\napi = 1\n\
         description = \"An unofficial extension installed from a developer folder.\"\n",
    )
    .unwrap();
    let data = dir.path().join("data");
    rawmakase_extensions::store::Store::new(&data)
        .add_developer(&example_dir)
        .unwrap();
    let missing_prog = dir.path().join("no-such-program");

    let setup_host = move |e: &mut Editor| {
        let missing = rawmakase_extensions::session::Launch {
            program: missing_prog.clone(),
            args: Vec::new(),
            dir: std::path::PathBuf::new(),
            env: Vec::new(),
            log: std::path::PathBuf::new(),
        };
        e.core.extensions = Host::start_for_tests(&data, missing, Duration::from_secs(30));
        e.onboarding.visible = false;
        e.open_preferences(crate::app::preferences::Tab::Extensions);
    };

    // 1. Installed tab with Official + Unofficial split.
    {
        let setup_host = setup_host.clone();
        crate::app::ui::shots::shot(
            "extensions-installed-split",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    // 2. Browse tab: Official + Unofficial (compatible, installed, incompatible, long name).
    {
        let setup_host = setup_host.clone();
        let mut reg = sample_registry();
        let target = rawmakase_extensions::current_target();
        reg.extensions.insert(
            1,
            Entry {
                id: "pro.stanczak.installed-demo".into(),
                name: "Installed Community Tool".into(),
                summary: "Already installed on this computer — clicking Installed opens its page."
                    .into(),
                author: "community".into(),
                repository: "https://github.com/community/installed-demo".into(),
                license: Some("MIT".into()),
                contributions: vec!["command".into()],
                releases: vec![Release {
                    version: "0.3.0".into(),
                    rawmakase: ">=0.1".into(),
                    api: Some(1),
                    targets: vec![target],
                }],
            },
        );
        crate::app::ui::shots::shot(
            "extensions-browse-loaded",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
                e.extension_page
                    .set_registry(super::page::RegistryState::Loaded(Loaded {
                        registry: reg,
                        offline_reason: None,
                    }));
                e.extension_page.show_browse();
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    // 2b. Browse tab: incompatible + already-installed rows visible at top.
    {
        let setup_host = setup_host.clone();
        let mut reg = sample_registry();
        reg.extensions.remove(0);
        let target = rawmakase_extensions::current_target();
        reg.extensions.insert(
            0,
            Entry {
                id: "pro.stanczak.installed-demo".into(),
                name: "Installed Community Tool".into(),
                summary: "Already installed on this computer — clicking Installed opens its page."
                    .into(),
                author: "community".into(),
                repository: "https://github.com/community/installed-demo".into(),
                license: Some("MIT".into()),
                contributions: vec!["command".into()],
                releases: vec![Release {
                    version: "0.3.0".into(),
                    rawmakase: ">=0.1".into(),
                    api: Some(1),
                    targets: vec![target],
                }],
            },
        );
        crate::app::ui::shots::shot(
            "extensions-browse-states",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
                e.extension_page
                    .set_registry(super::page::RegistryState::Loaded(Loaded {
                        registry: reg,
                        offline_reason: None,
                    }));
                e.extension_page.show_browse();
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    // 3. Browse tab: empty search result.
    {
        let setup_host = setup_host.clone();
        crate::app::ui::shots::shot(
            "extensions-browse-empty",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
                e.extension_page
                    .set_registry(super::page::RegistryState::Loaded(Loaded {
                        registry: sample_registry(),
                        offline_reason: None,
                    }));
                e.extension_page.set_search("nonexistent");
                e.extension_page.show_browse();
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    // 4. Browse tab: error loading registry.
    {
        let setup_host = setup_host.clone();
        crate::app::ui::shots::shot(
            "extensions-browse-error",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
                e.extension_page
                    .set_registry(super::page::RegistryState::Failed(
                    "Could not reach https://pch.github.io/rawmakase-extensions/registry.json: \
                     dns failed"
                        .into(),
                ));
                e.extension_page.show_browse();
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    // 5. Browse tab: offline cached fallback.
    {
        crate::app::ui::shots::shot(
            "extensions-browse-offline",
            egui::Vec2::new(1100., 760.),
            move |e, _| {
                setup_host(e);
                e.extension_page
                    .set_registry(super::page::RegistryState::Loaded(Loaded {
                        registry: Registry {
                            extensions: vec![sample_registry().extensions.remove(0)],
                            ..sample_registry()
                        },
                        offline_reason: Some("connection timed out".into()),
                    }));
                e.extension_page.show_browse();
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }
}
