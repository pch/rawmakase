# Keyboard shortcuts

Status: Current.

RAWmakase's shortcuts follow Lightroom's. Press **Cmd+/** (Ctrl+/ on Windows and
Linux) for the reference card of every shortcut, or open **Preferences >
Shortcuts** to change them. The card shows your keys too; a key you give a command
the card has no row for is listed under **Your keys**. In this page **Cmd** is ⌘ on a Mac and Ctrl elsewhere,
**Ctrl** is the Mac's Control key, and **Alt** is Option on a Mac.

## Changing a shortcut

Preferences > Shortcuts lists every command with its keys, grouped as the
reference card groups them. Type in the search field to find a command by what it
does or by its keys: `crop`, `cmd shift e` and `⌘⇧E` all work.

- Click a key to change it, then press the new key with its modifiers. Escape
  keeps the keys as they were; Delete (or Backspace) takes that key away; a
  click anywhere else stops waiting for the key.
- Click **+** to give a command another key.
- **Reset** gives one command its default keys back; **Reset All** does it for
  every command.
- Rows with a lock are fixed: Undo, Redo and Select All (the text-editing keys,
  and the Edit menu's on a Mac), and keys a control reads itself, such as Up and
  Down over a slider.

A key you press is checked before it is used. These are refused, with the reason
shown under the row:

- the keys the system and text fields keep: Cmd+C, Cmd+V, Cmd+X, Cmd+A, Cmd+Z,
  Cmd+Shift+Z, and Ctrl+Y on Windows and Linux; on a Mac also Cmd+Q, Cmd+W,
  Cmd+H and Cmd+M, and the menu's own Cmd+O (Open Catalog…) and Cmd+Shift+O (Add
  Folder…);
- a modifier that already means something for that command: Shift after a rating
  goes on to the next photo, so a rating's key can't hold Shift;
- a plain key for a command that works while you type in a field (Preferences,
  these shortcuts, the filters, dismissing the messages): it needs Cmd, or an F
  key;
- a key a control keeps where the command works: Up or Down in Develop, alone or
  with Shift, which nudge the slider under the pointer; Space, which opens
  the Loupe from the grid and toggles the zoom in the Loupe and Develop, as in
  Lightroom; and in Develop Space with any modifier, which pans while it is held
  with a tool open;
- on Windows, the keys Windows turns into Cut, Copy or Paste before RAWmakase sees
  them (see [Windows](#windows)).

## Conflicts

Two commands may share a key when they never work in the same place: J cycles the
grid's cell style in the Library and shows clipping in Develop. Where both work, a
press of the key runs **neither**: the message line names both commands, and
Preferences marks both rows ("Conflicts with …"). Tick **Show conflicts only** to
list them alone. The default shortcuts have no conflicts.

A key of a tool or a Library view comes before the same key everywhere else, as X
swaps the crop's orientation in Crop instead of rejecting the photo. When you give a
key to a tool's command that Develop also uses, the tool's command runs while the
tool is open, and Develop's otherwise; Preferences says so under the row. Only a
command that can run at that moment counts: with a text field holding the keys,
Crop doesn't, so Preferences keeps Cmd+, even if Crop has it too. When two commands
share a key there and something else has it below them, none of them runs.

## Extensions' commands

An enabled extension's commands are listed under **Extensions** in Preferences
> Shortcuts, as `<extension>/<command>` (`dev.jane.analog/film-look`), and take
keys like any other command. A default key from the extension's manifest isn't
checked against the built-in keys when it is written, so it may conflict with
one; Preferences then marks both rows and a press of it runs neither, as above.
Your keys for an extension's command are kept in `keymap.toml` while the
extension is disabled or uninstalled (listed as not known to this release), and
take effect again when it comes back.

## The key map file

Your shortcuts are kept in `keymap.toml` in RAWmakase's data folder (shown at the
top of Preferences > Shortcuts):

- macOS: `~/Library/Application Support/RAWmakase/keymap.toml`
- Windows: `%APPDATA%\RAWmakase\keymap.toml`
- Linux: `~/.local/share/rawmakase/keymap.toml` (`$XDG_DATA_HOME/rawmakase`)

`RAWMAKASE_DATA_DIR` moves the whole data folder. The file holds only the
commands you changed, each with its whole list of keys; every other command keeps
the current release's defaults, so new default shortcuts arrive with an update:

```toml
version = 1

[bindings]
crop = ["R"]                  # Crop on R alone, not C
loupe = ["E", "Return"]
"compare" = []                # Before alone has no key
"panels:left" = ["Cmd+Alt+L"]
"label:green" = ["F9"]        # a command with no default key
```

A key is written as its modifiers, then the key, joined by `+`, as the
reference card writes it: `Cmd+Alt+Shift+K`, `Shift+F8`, `Cmd+/`, `Esc`,
`Return`, `Page Up`. `Cmd`, `Ctrl`, `Alt` and `Shift` are the modifiers
(`Command`, `Control` and `Option` read too; outside the Mac `Ctrl` is
`Cmd`). Keys are letters, digits, `F1` to `F35`, `Esc`, `Return`, `Tab`,
`Space`, `Delete`, `Backspace`, `Up`, `Down`, `Left`, `Right`, `Home`,
`End`, `Page Up`, `Page Down`, `Insert`, and the symbols the keyboard types:
`` ` `` `-` `=` `+` `[` `]` `{` `}` `\` `|` `;` `:` `'` `,` `.` `/`
`?` `!`. The commands' ids are [listed below](#command-ids).

Preferences edits the file in place: your comments, the order of its lines, and
entries this release doesn't know (a newer release's or an extension's) stay as
they are. Older releases don't read the file at all.

When the file can't be used, RAWmakase says so at start-up and uses the default
shortcuts:

- If it isn't valid TOML, isn't shaped as above, or was written by a newer
  release (a higher `version`), it is left exactly as it is, and Preferences >
  Shortcuts shows a banner and changes nothing. Fix it and restart, or click
  **Reset All**, which keeps it as `keymap.toml.broken` and starts a new one.
- If one command's entry is wrong (`crop = "R"` instead of `["R"]`, a key with a
  typo, a refused key, or any entry for a fixed command, even `undo = []`), that
  command keeps its defaults, Preferences lists the
  entry as skipped, and the entry stays in the file until you give the command
  new keys.

Each change is saved on top of what the file holds at that moment, so a second
RAWmakase running at the same time, or an entry added by hand, keeps its changes;
a RAWmakase picks up the other's keys when it saves one of its own, or at its next
start. If the file was changed meanwhile so that it no longer reads, or a newer
release rewrote it, the change isn't saved, the file is left as it is, and the
default shortcuts apply as above.

If saving the file fails, the shortcuts in effect are whatever the file holds
afterwards, and the message line says what happened.

## Slider Keys

Shift+K or Slider Keys in the photo's menu turns on Slider Keys in Develop:
hold a slider's letter and press the arrows, turn the wheel, or drag up and down
on the photo to move it, Shift by more and Option by less. Up and Right raise
it. While the mode is on, the status bar at the bottom says "Slider Keys On".
The slider is lit in its panel while it moves, and the change is one History step
once the letter is let go. An arrow still held after its letter is let go moves
nothing, rather than move on to the next photo, until it is let go or another
letter is held. With a mask selected in Masking, the mask's slider moves.

| Letter | Slider | Letter | Slider |
| --- | --- | --- | --- |
| E | Exposure | T | Temp |
| C | Contrast | G | Tint |
| H | Highlights | X | Texture |
| S | Shadows | L | Clarity |
| W | Whites | D | Dehaze |
| B | Blacks | V | Vibrance |
| | | A | Saturation |

Each slider's key is a command of its own (`slider_keys:exposure` and the
rest), so Preferences > Shortcuts changes it or removes it like any other; a
slider without a key is not moved from the keyboard. Slider Keys' keys win over
Develop's on the same key while the mode is on, and a tool's keys win over
them. The default letters go by their place on the keyboard, named as on a US
keyboard, as the Basic panel's keys do. While the mode is on, these letters pressed alone
run no command in Develop, and alone they change nothing. Pressed with a
modifier they keep their commands (Shift+W still opens Masking), and an open
tool keeps its own keys (Crop's X and A). Its on/off state is remembered across
restarts.

## Keyboard layouts

A shortcut goes by the character its key types, so it follows your layout: on
Dvorak, G is the key that types G. Two exceptions keep the keys where Lightroom
has them:

- The number row goes by its place, so the ratings and labels work on layouts
  whose digit row types other characters unshifted (AZERTY's `&é"'(-è_çà`), and
  Shift+5 is still 5 and go on.
- The Basic panel's `. , = -` go by their place.

Many layouts need Shift or Alt (Option, AltGr) to type a symbol: German types `/`
with Shift+7. On a symbol key Shift and Alt are therefore ignored unless the
shortcut names them, so Cmd+/ works on German and French keyboards as it does on a
US one. When you capture a symbol key in Preferences, it is saved without the
Shift or Alt you needed to type it, and as the command reads keys: a Basic
panel key by its place, anything else by what it types. A key you write in the
file is read the same way. For the Basic panel's slider commands (select the
next or previous slider, raise or lower it) every key goes by its place, as their
default keys do. For any other command a key goes by what it types, except a
digit, which goes by its place; when a number-row key could be either (AZERTY
types `'` on the 4 key), the digit's command comes first.

## macOS menu

The menu bar has Lightroom Classic's items for the key map's commands: Photo's
Open in Loupe, Stacking, Create Virtual Copy, Rotate, Set Flag, Set Rating, Set
Color Label, Develop Settings (with Match Total Exposures and Apply Camera Aspect Marker) and the delete items;
Develop's New Snapshot…, New Preset…, Enable Auto Sync, Reset Crop and Set
Before;
Tools' Crop, Spot Removal, White Balance Selector, Masking (Create New Mask),
Targeted Adjustment and Guided Upright; Edit's Select None, Deselect Active
Photo and Select Flagged Photos; and View's Grid, Compare, Survey, the zoom
items, Magnifier, Before/After (including Match Lens Profile), Reference View, Camera Thumbnail, Show
Clipping, Loupe Info, Grid View Style, Edit Panels (Basic, Color, Detail,
Optics, Effects, Previous/Next Category, Presets, Looks, History), Toggle Side Panels,
Toggle All Panels and Hide All but the Photo, with a check mark on the
views that are on. An item runs its command as its key
does and is on wherever the key would run it (never over the People view).
Keys pressed in the same instant as an item is chosen are left, so none acts
first on another selection; items chosen together run one after another. With a tool open, the tool keeps
its keys (X turns the crop, plain Delete takes a spot away), while the menu's
Rejected and Delete Photos…, and Delete with Cmd or Option, still go to the photo.

The menu bar shows a command's key when it holds Cmd, every place the command
works has it, and no other command shares it: Preferences… (Cmd+,), Export…
(Cmd+Shift+E, the Library's and Develop's) and Keyboard Shortcuts (Cmd+/) by
default, and whatever you give them. An item on a key you gave it waits
whenever the key itself wouldn't run the command, as while you type in a field,
a menu is open or a control has the focus. An item still on its own menu key
(Cmd+Shift+E, Cmd+, or Cmd+/) works as it always has, while you type too. Plain keys aren't shown in the menu but work as listed.
The File menu's Open Catalog…, Add Folder… and Close Window and the Edit menu's
Undo, Redo, Cut, Copy, Paste and Select All keep their keys. File › Open Recent
lists the catalogs opened last, with Clear Menu below them; they have no keys.

## Windows

Windows' keyboard handling turns some keys into Cut, Copy or Paste before
RAWmakase sees them: Insert with Ctrl or Shift, and Delete with Shift, whatever
else is held. Ctrl+Shift+X and Ctrl+Alt+Shift+X arrive the same way as
Ctrl+Shift+Delete. Preferences refuses them as keys on Windows. Ctrl+Alt+X works.

Because of this, **Move to Trash's default Ctrl+Alt+Shift+Delete doesn't work on
Windows** ([#972](https://github.com/pch/rawmakase/issues/972)). Use Move to
Trash from the thumbnail's menu, or give it another key in Preferences > Shortcuts.

## Command ids

The ids the key map file uses, which are also automation's and MIDI's action
names where they have one. Fixed commands keep their keys.

| Id | Command |
| --- | --- |
| `undo` | Undo (fixed) |
| `redo` | Redo (fixed) |
| `rating:0` | No stars |
| `rating:1` | One star |
| `rating:2` | Two stars |
| `rating:3` | Three stars |
| `rating:4` | Four stars |
| `rating:5` | Five stars |
| `pick` | Pick |
| `reject` | Reject |
| `unflag` | Unflag |
| `label:red` | Label red |
| `label:yellow` | Label yellow |
| `label:green` | Label green |
| `label:blue` | Label blue |
| `label:purple` | Label purple |
| `label:none` | No label |
| `toggle_label:red` | Toggle the red label |
| `toggle_label:yellow` | Toggle the yellow label |
| `toggle_label:green` | Toggle the green label |
| `toggle_label:blue` | Toggle the blue label |
| `toggle_label:purple` | Toggle the purple label |
| `copy` | Copy settings |
| `paste` | Paste settings |
| `paste_previous` | Paste settings from previous photo |
| `sync` | Sync settings |
| `reset` | Reset all settings |
| `auto_tone` | Auto settings |
| `auto_white_balance` | Auto white balance |
| `curve:linear` | Tone curve: linear |
| `curve:medium_contrast` | Tone curve: medium contrast |
| `curve:strong_contrast` | Tone curve: strong contrast |
| `export_dialog` | Export… |
| `export_previous` | Export with previous |
| `toggle:bw` | Convert to black & white or back to color |
| `treatment:bw` | Black & white |
| `treatment:color` | Color |
| `compare` | Before alone |
| `camera_thumbnail` | Camera thumbnail (the embedded JPEG) |
| `clipping` | Show shadow and highlight clipping |
| `zoom` | Toggle zoom / fit |
| `fit` | Fit |
| `crop` | Crop & Straighten |
| `remove` | Spot removal |
| `white_balance` | White balance selector |
| `mask` | Masking |
| `mixer:hue` | Color mixer: hue |
| `mixer:sat` | Color mixer: saturation |
| `mixer:lum` | Color mixer: luminance |
| `library` | Library |
| `develop` | Develop |
| `loupe` | Open the Loupe |
| `next` | Next photo |
| `previous` | Previous photo |
| `panels:sides` | Hide / show the side panels |
| `panels:all` | Hide / show the side panels and filmstrip |
| `panels:left` | Left panel |
| `panels:right` | Right panel |
| `panels:filmstrip` | Filmstrip |
| `panels:presets` | Fold / open Presets, Looks and History |
| `chrome` | Hide all but the photo |
| `messages:dismiss_all` | Dismiss the messages in the top bar |
| `chrome:show` | Leave Lights Out, or else the whole-window mode |
| `fullscreen` | Full screen |
| `lights_out` | Cycle Lights Out: dim, off, on |
| `virtual_copy` | Create virtual copy |
| `import_photos` | Import Photos… |
| `preferences` | Preferences |
| `shortcuts` | Keyboard shortcuts |
| `shortcuts:clear_search` | Clear the shortcuts search |
| `flag:raise` | Raise the flag |
| `flag:lower` | Lower the flag |
| `toggle_pick` | Toggle pick |
| `rating:lower` | Lower the rating |
| `rating:raise` | Raise the rating |
| `filters` | Turn the filters off / on |
| `library:find` | Search in the Library: the grid's Search field (Cmd+F), with the window's bars and lights back |
| `library:compare` | Compare the active photo with the next |
| `library:survey` | Survey the selected photos |
| `close_view` | Back to the grid |
| `grid:cell_style` | Cycle the grid cell style |
| `grid:row_up` | Move the active photo a row up |
| `grid:row_down` | Move the active photo a row down |
| `grid:page_up` | Move the active photo a page up |
| `grid:page_down` | Move the active photo a page down |
| `first_photo` | First photo |
| `last_photo` | Last photo |
| `quick:toggle` | Add to or take out of the target collection (the Quick Collection unless another is set) |
| `quick:show` | Show the Quick Collection |
| `quick:clear` | Clear the Quick Collection |
| `quick:save` | Save the Quick Collection as a collection (Cmd+Alt+B) |
| `collection:new` | Create a collection (Cmd+N, in the Library) |
| `delete` | Move to Trash, or remove from the catalog |
| `remove_from_catalog` | Remove from the catalog |
| `delete_rejected` | Delete the rejected photos |
| `trash` | Move to Trash |
| `rename` | Rename the photo, or the selected photos |
| `stack:group` | Group into stack |
| `stack:unstack` | Unstack |
| `stack:toggle` | Collapse / expand the stack |
| `stack:to_top` | Move to the top of the stack |
| `merge_hdr` | Merge the selected photos to HDR |
| `merge_panorama` | Merge the selected photos to a panorama |
| `edit_in` | Edit in the first external editor (Cmd+E, in the Library and Develop) |
| `metadata:save` | Save Metadata to Files (Cmd+S) |
| `rotate_left` | Rotate left |
| `rotate_right` | Rotate right |
| `reset_crop` | Reset the crop, straightening, rotation and flips (Cmd+Alt+R, in Develop) |
| `select_all` | Select all (fixed) |
| `select_none` | Select none |
| `deselect_active` | Deselect the active photo |
| `select_flagged` | Select the flagged photos (Cmd+Alt+A) |
| `people:confirm` | Confirm the faces chosen, or name the groups chosen (People view; Return) |
| `people:not_them` | Say the faces chosen are not this person (People view; Delete) |
| `info` | Cycle photo info |
| `compare_view:previous_candidate` | Previous candidate |
| `compare_view:next_candidate` | Next candidate |
| `compare_view:make_select` | Make the candidate the select |
| `compare_view:swap` | Swap select and candidate |
| `zoom:100` | Zoom to 100% |
| `zoom:in` | Zoom in |
| `zoom:out` | Zoom out |
| `magnifier` | Magnifier over the photo |
| `before_after:copy_to_before` | Copy After to Before |
| `before_after:copy_to_after` | Copy Before to After |
| `before_after:swap` | Swap Before and After |
| `before_after:left_right` | Before and after, left and right |
| `before_after:top_bottom` | Before and after, top and bottom |
| `before_after:split` | Before and after, split |
| `match_exposures` | Match total exposures |
| `auto_sync` | Toggle Auto Sync |
| `new_preset` | New Develop Preset |
| `new_snapshot` | New Snapshot (Cmd+N in Develop) |
| `targeted:tone_curve` | Targeted adjustment: Tone Curve |
| `targeted:hue` | Targeted adjustment: Hue |
| `targeted:saturation` | Targeted adjustment: Saturation |
| `targeted:luminance` | Targeted adjustment: Luminance |
| `targeted:black_white` | Targeted adjustment: B&W mix |
| `reference_view` | Reference View |
| `histogram` | Show the histogram (no key by default) |
| `vectorscope` | Show the vectorscope (no key by default) |
| `vectorscope_sample_points` | Show the vectorscope's sample points, showing the scope first if it is hidden; again hides them (no key by default) |
| `guided_upright` | Guided Upright: draw guides |
| `tool:finish` | Finish the crop or the guides |
| `tool:close` | Put the open tool away |
| `tool:delete` | Delete the selected spot, guide, red eye or mask |
| `brush:smaller` | Smaller brush or red eye (Shift: feather) |
| `brush:larger` | Larger brush or red eye (Shift: feather) |
| `crop:swap_orientation` | Swap the crop's orientation |
| `crop:aspect_lock` | Lock or unlock the crop's aspect |
| `crop:next_overlay` | Next crop overlay |
| `crop:turn_overlay` | Turn the crop overlay |
| `remove:new_source` | New source for the selected spot |
| `remove:hide_pins` | Hide spot pins |
| `remove:visualize` | Visualize spots |
| `generate:send` | Send the area painted to its generator |
| `mask:back` | Stop aiming, drop the mask not yet drawn, or close Masking |
| `mask:overlay` | Show or hide the mask overlay |
| `mask:invert` | Invert the selected mask (no key by default) |
| `mask:switch_brush` | Switch between brushes A and B |
| `mask:new_brush` | New brush mask |
| `mask:new_linear` | New linear gradient mask |
| `mask:new_radial` | New radial gradient mask |
| `mask:new_color_range` | New color range mask |
| `mask:new_luminance_range` | New luminance range mask (no key by default) |
| `mask:new_entire_image` | New entire image mask (no key by default) |
| `mask:new_object` | New object mask (no key by default) |
| `mask:new_subject` | New subject mask (no key by default) |
| `mask:new_sky` | New sky mask (no key by default) |
| `mask:new_background` | New background mask (no key by default) |
| `basic:next` | Select the next Basic slider |
| `basic:previous` | Select the previous Basic slider |
| `basic:increase` | Raise the selected Basic slider (Shift: more, Option: less) |
| `basic:decrease` | Lower the selected Basic slider (Shift: more, Option: less) |
| `slider_keys` | Turn Slider Keys on or off |
| `slider_keys:exposure` | Slider Keys: the key held for Exposure (default E, by its place) |
| `slider_keys:contrast` | Slider Keys: the key held for Contrast (default C, by its place) |
| `slider_keys:highlights` | Slider Keys: the key held for Highlights (default H, by its place) |
| `slider_keys:shadows` | Slider Keys: the key held for Shadows (default S, by its place) |
| `slider_keys:whites` | Slider Keys: the key held for Whites (default W, by its place) |
| `slider_keys:blacks` | Slider Keys: the key held for Blacks (default B, by its place) |
| `slider_keys:temp` | Slider Keys: the key held for Temp (default T, by its place) |
| `slider_keys:tint` | Slider Keys: the key held for Tint (default G, by its place) |
| `slider_keys:texture` | Slider Keys: the key held for Texture (default X, by its place) |
| `slider_keys:clarity` | Slider Keys: the key held for Clarity (default L, by its place) |
| `slider_keys:dehaze` | Slider Keys: the key held for Dehaze (default D, by its place) |
| `slider_keys:vibrance` | Slider Keys: the key held for Vibrance (default V, by its place) |
| `slider_keys:saturation` | Slider Keys: the key held for Saturation (default A, by its place) |
| `keyword_set:1` | Add or remove the keyword of Keyword Set slot 1 (to `keyword_set:9`, slot 9) |
| `keyword_set:2` | Keyword Set slot 2 |
| `keyword_set:3` | Keyword Set slot 3 |
| `keyword_set:4` | Keyword Set slot 4 |
| `keyword_set:5` | Keyword Set slot 5 |
| `keyword_set:6` | Keyword Set slot 6 |
| `keyword_set:7` | Keyword Set slot 7 |
| `keyword_set:8` | Keyword Set slot 8 |
| `keyword_set:9` | Keyword Set slot 9 |
| `keyword_set:next` | Next Keyword Set |
| `keyword_set:previous` | Previous Keyword Set |
| `develop:category:basic` | Edit: Basic (Option+1) |
| `develop:category:color` | Edit: Color (Option+2) |
| `develop:category:detail` | Edit: Detail (Option+3) |
| `develop:category:optics` | Edit: Optics (Option+4) |
| `develop:category:effects` | Edit: Effects (Option+5) |
| `develop:category:prev` | Previous Edit category (Option+Up) |
| `develop:category:next` | Next Edit category (Option+Down) |
| `develop:presets` | Open Presets (no key by default) |
| `develop:looks` | Open Looks (no key by default) |
| `develop:history` | Open History (no key by default) |
