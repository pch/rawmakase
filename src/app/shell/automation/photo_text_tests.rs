//! A photo's Title, Caption and Note through the control socket, as the
//! MCP server's `set_photo_metadata` sends them (issue 1440): on the photo
//! named only, one undoable step, the files left alone.
use super::collection_tests::{ask, editor};
use crate::app::Editor;
use crate::catalog::PhotoId;
use crate::metadata::{LangAlt, TextField, Value};
use serde_json::json;

fn title(e: &Editor, id: PhotoId) -> Option<Value<LangAlt>> {
    let catalog = e.library.as_ref().unwrap().session.catalog();
    catalog
        .descriptive(id)
        .unwrap()
        .text(TextField::Title)
        .cloned()
}
fn note(e: &Editor, id: PhotoId) -> String {
    let catalog = e.library.as_ref().unwrap().session.catalog();
    catalog.note(id).unwrap()
}

#[test]
fn title_caption_and_note_are_set_on_the_photo_named_as_one_step() {
    let (_dir, data, mut e, ids) = editor();
    let files: Vec<_> = e
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .map(|p| (p.path.clone(), std::fs::read(&p.path).unwrap()))
        .collect();
    // The selection is another photo: the command never acts on it.
    e.library.as_mut().unwrap().make_active(ids[1]);

    let reply = ask(
        &mut e,
        data.path(),
        json!({"cmd":"set_photo_metadata","photo_id":ids[0].0,"title":"Harbour",
               "caption":"Dawn over the harbour  ","note":"Ask Anna about the print"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["result"]["photo"],
        json!({"id": ids[0].0, "title": "Harbour", "caption": "Dawn over the harbour",
               "note": "Ask Anna about the print"})
    );
    assert_eq!(title(&e, ids[1]), None);
    assert_eq!(note(&e, ids[1]), "");

    // A field left out stays; empty clears.
    let reply = ask(
        &mut e,
        data.path(),
        json!({"cmd":"set_photo_metadata","photo_id":ids[0].0,"title":""}),
    );
    // Only the fields asked about come back: the note isn't read out.
    assert_eq!(
        reply["result"]["photo"],
        json!({"id": ids[0].0, "title": ""}),
        "{reply}"
    );
    assert_eq!(
        e.library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .descriptive(ids[0])
            .unwrap()
            .caption,
        Some(Value::Set(LangAlt::new("Dawn over the harbour")))
    );
    assert_eq!(note(&e, ids[0]), "Ask Anna about the print");

    // Each call is one step.
    e.sync_undo();
    e.undo();
    assert_eq!(title(&e, ids[0]), Some(Value::Set(LangAlt::new("Harbour"))));
    e.undo();
    assert_eq!(title(&e, ids[0]), None);
    assert_eq!(note(&e, ids[0]), "");
    e.redo();
    assert_eq!(note(&e, ids[0]), "Ask Anna about the print");

    for (path, bytes) in files {
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn set_photo_metadata_refuses_a_missing_photo_or_no_field() {
    let (_dir, data, mut e, ids) = editor();
    for (request, code) in [
        (
            json!({"cmd":"set_photo_metadata","photo_id":9999,"note":"x"}),
            "not_found",
        ),
        (
            json!({"cmd":"set_photo_metadata","photo_id":ids[0].0}),
            "invalid_request",
        ),
        (
            json!({"cmd":"set_photo_metadata","note":"x"}),
            "invalid_request",
        ),
    ] {
        let reply = ask(&mut e, data.path(), request.clone());
        assert_eq!(reply["code"], code, "{request}: {reply}");
    }
    assert_eq!(note(&e, ids[0]), "");
}
