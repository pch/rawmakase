---
name: menu
description: Put a command in the macOS menu bar where Lightroom Classic has it. Use when adding a user-facing command or feature ("add it to the menu", "where is this in the menu bar", "Lightroom has this under Photo"), when a feature is reachable only from a thumbnail menu, the "⋯" menu or a key, or when reviewing a change that adds a key map command.
---

# Put a command in the menu bar

The menu bar is macOS only; every item must stay reachable by its key, a
panel or a context menu elsewhere. Names and places follow Lightroom Classic,
as the rest of the interface does.

## 1. Does it belong?

- **Yes** when Lightroom Classic has the item in a menu: use its menu, its
  submenu and its label word for word ("Rotate Left (CCW)", "Set Flag ›
  Rejected", "Copy Settings…" with the ellipsis when it opens a window).
- **Yes** for a RAWmakase command with no Lightroom item but a clear menu
  (Develop's Reference View sits with Lightroom's View items).
- **No** for keys that only act inside a tool or a field: brush size, slider
  steps, the crop's aspect lock, the shortcut sheet's own keys.
- **No** for a second item with the same command: one place per command.

## 2. A key map command (most cases)

The command is in `crates/rawmakase-app/src/app/shell/commands/registry.rs`.
Add one line to `MENUS` in `src/window_platform/menu.rs`, in Lightroom's
order:

```rust
command("virtual_copy", "Create Virtual Copy"),
```

- A submenu is an entry with a title: `("Photo", Some("Set Flag"), &[...])`.
  A menu or submenu named again is the one made before; entries named after
  it go on below it.
- A separator before an item: its id in `separated`.
- Nothing else is needed. `Action::Command` items are on wherever one of the
  command's bindings is live and photos show (`Editor::menu_state`), show the
  command's Cmd chord when the key map allows one and AppKit can show it
  (`native_menu::menu_chord`, `Editor::menu_chords`), and run as a press of
  the command's key: `FrameKeys::choose` adds a press with `Press::chosen` set, which
  `FrameKeys::take`, `is`, `take_first` and `presses` hand to the binding's
  own handler. Items chosen after one wait for the next frame
  (`Editor::menu_actions`), so they run in the order they were chosen, and a
  frame with a chosen press offers no key presses (`FrameKeys::presses`): a key
  pressed with it could otherwise act first, on another selection.
- An item that toggles (Enable Auto Sync) shows its check mark from
  `menu_state`'s `checked`.

If the feature has no command yet and deserves a key, add the command to the
registry first (with its pins in `keymap_pins_editor_tests.rs`), then the
line above. Otherwise add an `Action` variant in
`crates/rawmakase-app/src/platform/menu.rs` (and to `Action::ALL`), its
availability in `menu_state` and its run in `menu_action`
(`src/app/shell/native_menu.rs`).

## 3. Check the handler

A chosen press has no key (`KeyCode::F35`, no modifiers) and matches no chord.

- A handler that reads `press.key` itself, or returns early for a reason that
  belongs to the key, not the command, won't run it. With a tool open the tool
  keeps its keys, but the menu's items act on the photo
  (`Editor::develop_delete_key` leaves only a plain Delete key to the tool).
- A handler that removes its press from the input uses `remove_press`, which
  takes a chosen press instead.
- An item stays on where its key would do nothing (Paste Settings with nothing
  copied), as the key does; grey it in `menu_state` only when the handler's
  condition is cheap to ask.

## 4. Tests

`src/app/shell/menu_pins_editor_tests.rs` checks every `Action::Command` item
with no changes to it:

- each is on in at least one place, and wherever it is on, a handler takes it;
- outside a tool, choosing it changes the editor as its default key does.

```sh
cargo test -p rawmakase --lib -- menu_pins
```

A new `Action` variant needs its own test in `native_menu.rs`'s tests:
availability (off behind a window, while busy, over the People view) and
what it runs.

## 5. Docs

- `docs/shortcuts.md`, "macOS menu": the items the menus gained.
- The feature's own doc, where it says how to reach it: "Photo › Set Flag ›
  Rejected in the macOS menu bar".
- `docs/code-map.md` when a new `Action` or menu is added.
