# Looks browser: plan

Status: Plan (2026-12-01), built. Where the build differs, [notes](#build-notes) say so.

Choosing a profile or look today means opening Basic's Profile drop-down, finding
a group's submenu and reading names. Nothing shows what a look does to the photo
until it is applied, and trying five looks takes five round trips through the
menu. Presets already solve this: the Presets tab shows each preset as a tile
of the open photo, previews it on the main view while hovered, and applies it on
a click. This plan gives looks the same treatment, as Lightroom's profile
browser does, without taking over the Basic panel as Lightroom's does.

## Goals

- See every profile and look the Profile menu offers as a tile of the open photo
  rendered with it, grouped as the menu groups them.
- Hover a tile to see the look on the main view; click it to apply it.
- Star looks as favorites from the tiles; favorites come first, as in the menu.
- Find a look by name once there are many (imported packs, LUTs).
- Keep the Profile drop-down for quick switching, and reach the browser from it.

## Non-goals (this plan)

- An Amount slider in the browser. Amount stays under the drop-down in Basic,
  its one place; the inspector stays on screen beside the tab.
- A before/after key while browsing, a "contact sheet" of all looks on one
  image, or tiles rendered from a sample photo.
- Managing profiles from the tab (rename, regroup, remove, hide groups). Manage
  Profiles stays the place, reachable from the tab's header.
- Per-film-stock sections inside a group (`MenuEntry::section` is listed but
  not yet filled in by the listing).

## Anti-goals

- **The browser never slows editing.** No tile renders while a slider moves or
  the main view renders; a hover preview never blocks the UI thread. darktable
  and Capture One are criticised for exactly that.
- **No look renders differently because of the browser.** A tile and a click
  go through the same profile choice the menu makes.
- **Basic doesn't change shape.** The drop-down, Amount and the panel's layout
  stay as they are; the browser is a place you go to, not a mode Basic enters.

## Where it lives: approaches

1. **Browser inside Basic, as Lightroom.** A button turns Basic into a grid
   until closed. Rejected: Basic is narrow and holds the sliders below the
   profile, and a panel that turns into something else is the part of
   Lightroom's browser people find confusing.
2. **A grid in place of the drop-down's menu.** Rejected: a popup closes on any
   click outside it, has no room for groups and search, and stays open for less
   time than the tiles take to render.
3. **A Looks tab beside Presets and History (chosen).** The same tab panel,
   tiles, hover preview and click as Presets, with the drop-down kept and a
   button beside it that opens the tab. It reuses the preset tiles' machinery
   instead of growing a second one, and it is where users already look for
   "try this on my photo".

## Design

### The tab

- `DevelopTab` gains `Looks`, between Presets and History, saved as `"looks"`.
  An unknown saved value still reads as Presets.
- Header row, as the Presets tab's: a search field, the Grid/List toggle (the
  tab's own saved choice, `PresetView`'s values), and the manage icon, which
  opens Manage Profiles.
- Body, in the Profile menu's order and grouping: Favorites (when any), the
  top-level profiles (the camera's own, RAWmakase Standard and Color, Adobe's
  "Profiles" group, and "Default (camera matrix)" where the menu offers it), then
  one collapsible section per group that Manage Profiles doesn't hide, with
  their counts. Section open state works as the preset groups' does.
- The grouping comes from the Profile menu's `layout` (`profile_menu.rs`), moved
  where both the menu and the tab use it, so the two can't drift.
- Search filters tiles by title and group, ignoring case, and opens every group
  while it is active, as the preset filter does. No match shows the preset
  panel's empty state with "Clear search".

### A tile

- The open photo, as the current edit with this profile chosen, cut square from
  the middle, with the title on the name strip: `paint_tile` and `TileLayout`
  shared with the preset grid.
- Outlined when it is the edit's profile; a star in the corner toggles the
  favorite in `MenuChoices` and saves the session, as Manage Profiles' star
  does. The tile's hover text is its title, which a tile may cut, then the
  profile's copyright, as the menu item's is.
- List view: the same rows without pictures, for people who prefer names.

### Hover and click

- Hovering a tile for `HOVER_PREVIEW` shows the photo with that profile chosen
  on the main view, through `settings_on_screen`, and leaving it shows the edit
  again. At most one hover preview exists at a time, whichever tab draws it.
- A click applies the profile as one History step, exactly as choosing it in
  the menu does: `profile_amount` back to 100%, `profile_changed` for Temp and
  Tint, and the Treatment following the new profile (`follow_profile_treatment`,
  with the first-conversion mix when a black & white profile converts a color
  photo). The step's name matches the one the menu's choice records.
- The three places that choose a profile today (Basic's menu, Fit Camera Look,
  community profile download) each repeat "replace, Amount 1, profile_changed".
  That becomes one `Recipe` method that the tab uses too.

### Tiles' rendering

- `presets::thumbnails::Thumbnails` renders a tile as "the current edit with a
  change applied". Today the change is always a preset, by its library index
  and id. It becomes a value the tile carries: a preset, or a profile choice
  (`Option<Arc<CameraProfile>>`, `None` for the camera matrix). Everything else
  stays: generations, `QUIET`, idle-only batches, visible-plus-one-row tiles,
  the 2-thread low-priority pool, the 64 MB cache, keeping old tiles until the
  new ones land.
- The Looks tab has its own `Thumbnails`, so switching tabs keeps both caches.
  Look tiles need a key unique per listed profile. The favorites key
  (`manage::key(name, uuid)`) is not: two DCPs of the same name for the same
  camera share it, and the listing tells them apart only by their titles
  (`Groups::entry`). So a tile is keyed by the favorites key and its title, and
  "Default (camera matrix)" has a key of its own. The star keeps the favorites
  key, so those two DCPs are starred together, as Manage Profiles does.
- What starts a new generation for looks: the decode, the edit, the profile
  list, the monitor profile. The preset library does not.
- A look tile does not measure the first-conversion black & white mix; it uses
  the profile's treatment without it (as Fit Camera Look does). A black & white
  look's tile can differ slightly from the photo after the click. Said in a
  code comment where it is decided.

### Reaching it

- An icon button right of the Profile drop-down in Basic, "Browse looks",
  switches the tab panel to Looks (showing it if hidden), opens the current
  profile's group and scrolls it into view.
- The drop-down's contents don't change.

### Docs and tests

- Docs: the Profile section of `lightroom-profiles.md`, `code-map.md`, this
  page's status, and `docs/README.md`'s table.
- Tests at the boundaries that can break:
  - The generalized `Thumbnails` keeps every existing preset-tile test, plus a
    profile-tile batch, a generation started by a profile list change and not by
    a preset library change.
  - Editor tests: a click is one History step with Amount 100% and the
    Treatment followed; a hover previews and leaving ends it; a star saves the
    favorite; "Browse looks" opens the tab on the current group; a rendered
    (non-raw) photo lists only what its menu lists.
  - `shots_` images of the tab: typical (Fuji-ish open), favorites, a search with
    no match, long names, a failed tile, no photo open, List view, and Basic
    with the new button.

## Left to the builder

- The exact module for the shared `layout` and the shared tile painting.
- Whether the change carried by a tile is an enum or a small trait, and where
  the preset-only parts of `Inputs` (the library, Lensfun) go.
- The icon for "Browse looks" from the existing icon set, and the tab's icon.
- How the hover state is shared between tabs, as long as only one preview
  exists at a time and leaving either tab ends it.

## Build notes

- The tab's icon is Lucide's `film` (`assets/icons/film.svg`); its header has
  Manage Profiles behind a gear, where the Presets tab has its `+`.
- The Basic panel's Profile drop-down took each choice through
  `Recipe::choose_profile` too, with Fit Camera Look and the community profile
  download, so the four places choose alike.
- A favorite shows twice (Favorites and its group): a tile's widget id holds its
  section, so the two never share one.
- The hover preview shares the Presets tab's slot (`settings_on_screen`); only
  the tab drawn can hover, and leaving either tab ends its preview.
- Tried on a real photo (a grey beach): names such as Monochrome +R-ish and
  +Ye-ish were cut alike, so tile names take up to two lines (the preset tiles
  too). At the tab's default width a tile is about 100 points, small for
  telling subtle looks apart; widening the panel is the answer for now, not a
  third view the Presets tab lacks.
- An adversarial review by another provider's model (Gemini) found: a hover
  or tile of the photo's own look showed it at 100% where a click keeps its
  Amount; Browse looks missed a favorite whose group is hidden, and reopened
  Favorites for one that isn't; the tab panel waited for the next input to
  appear when Browse looks unfolded it; a look's hover outlived the places
  that end the Presets tab's; profiles compared by value each frame (megabytes
  for a LUT). All fixed. Left: a user group named "Favorites" shares the
  Favorites section's open state and widget ids; the sections are built each
  frame rather than cached as the preset list is; a failed look tile logs and
  names its texture as a preset's.
- Not covered by a test: long imported look names (past two lines the strip
  ends them with an ellipsis, as the preset tiles do).
