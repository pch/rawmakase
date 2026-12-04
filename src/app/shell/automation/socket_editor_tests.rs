//! `Editor`-backed integration tests for the local control socket transport.
use super::config::Settings;
use super::hub::{Hub, Msg};
use super::socket::{handle, start_at};
use crate::app::Editor;
use crate::app::shell::commands::{self, Command, Operation, PhotoTarget};
use crate::app::shell::host::noop_wake;
use eframe::egui;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[test]
fn clients_receive_only_their_own_results() {
    let (tx, rx) = mpsc::sync_channel(4);
    let clients: Vec<_> = (1..=2)
        .map(|id| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                handle(
                    &json!({"token":"t","cmd":"open","id":id}).to_string(),
                    "t",
                    &tx,
                    &noop_wake(),
                    &Arc::default(),
                    Duration::from_secs(5),
                )
                .unwrap()
            })
        })
        .collect();
    for _ in 0..2 {
        let Msg::Request(request) = rx.recv().unwrap() else {
            panic!()
        };
        assert!(request.begin());
        let Msg::Command(Command {
            operation: Operation::Open(PhotoTarget::Id(id)),
            ..
        }) = &request.messages[0]
        else {
            panic!()
        };
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        request
            .reply
            .send(Ok(commands::Reply {
                state: editor.command_state(),
                result: commands::Outcome::Search {
                    query: id.to_string(),
                },
                status: "applied",
            }))
            .unwrap();
    }
    for (index, client) in clients.into_iter().enumerate() {
        assert_eq!(
            client.join().unwrap()["result"]["query"],
            (index + 1).to_string()
        );
    }
}

#[test]
fn real_tcp_reply_contains_the_executed_requests_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::sync_channel(8);
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.controls = Hub::new(Settings::default(), rx);
    let handle = start_at(
        tx,
        editor.core.wake.clone(),
        dir.path().join("control.json"),
    )
    .unwrap();
    let port = handle.port();
    let token = handle.token().to_string();
    let client = std::thread::spawn(move || {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(
            stream,
            "{}",
            json!({"protocol":1,"request_id":"state-1","token":token,"cmd":"state"})
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !client.is_finished() {
        editor.control_commands(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let reply = client.join().unwrap();
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["protocol"], 1);
    assert_eq!(reply["request_id"], "state-1");
    assert_eq!(
        reply["state"],
        serde_json::to_value(editor.command_state()).unwrap()
    );
    drop(handle);
}
