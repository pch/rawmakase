# Interface languages

Status: Current.

Preferences > General > Language offers **English** and **简体中文**. Switching
applies on the next frame, without restarting or reopening a photo. The choice is
saved in `session.json` as `language: "en"` or `language: "zh-CN"`. English is the
default; missing, malformed and unsupported values fall back to English without
discarding other preferences. Older releases preserve the field as unknown data.

The catalogue covers built-in desktop controls, preferences, Library and Develop
panels, menus, tools, import/export controls and keyboard shortcuts. The macOS
application menu follows the same choice, including its full-screen action.
Installed system fonts supply Chinese glyphs through the existing
`fastframe-fonts` fallbacks; Linux needs a font with Chinese coverage installed,
such as Noto Sans CJK.

The command line, protocol, technical diagnostics, third-party extensions' own
text and names of imported assets keep their original text. Native file pickers
follow the operating system's language. Text not in the catalogue falls back to
English. File names, paths, user presets, keywords, metadata and saved history
are never translated as data. Panel collapse keys, command ids and shortcut
bindings stay in their original form across a language change.

## Adding text

`src/app/ui/i18n.rs` owns `Language`, the context's current choice and lookup.
`src/app/ui/i18n/catalogue.rs` holds English-message/Chinese-text pairs, sorted by
the English key. English messages are also the fallback, so no English catalogue
or additional runtime dependency is needed.
`Language::contextual` supplies a separate key and an English fallback for short
words whose meaning differs between controls.

Translate built-in text at its display boundary with `Language::text` or `tr`.
Keep the untranslated key when a shared widget uses a label for identity or
history; translate only its painted label and accessibility name. Do not pass
user content through lookup: a preset called `Cancel` must still be `Cancel`.
Use the shared widgets' `*_verbatim` paths for user names and manifest/protocol
text; those preserve both painted text and accessibility names. Shortcut rows
also retain whether a title came from a built-in command or an extension.

For dynamic messages, use `Language::format` with named placeholders and values
already formatted by Rust. Each value is inserted once, so braces in file names
or errors remain literal. Keep the same placeholders in both languages, and
translate built-in values before insertion when needed; preserve user values.

## Verification

Run `cargo test --locked -p rawmakase --lib app::ui::i18n` for catalogue, context,
session and picker interaction tests. The catalogue test checks ordering,
duplicates and placeholder preservation. The picker test clicks through both
languages and checks what is written to an isolated session file.

`RAWMAKASE_UI_SHOTS=<scratch directory> cargo test -p rawmakase --lib shots_`
draws every shot in both languages: the existing `<name>.png` in English and
`<name>-zh-CN.png` in Chinese. The language preference pages and empty workspace
have their own shots. Open both versions to check glyphs, spacing and clipping;
screenshots are inspection aids, not raster references.
