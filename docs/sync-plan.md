# Sync & Auto Sync UX Redesign

Goal: make Sync and Auto Sync harder to get wrong, and make it obvious what they
will write and where.

**Status:** Stage 1 is implemented on `claude/sync-thumbnail-refresh`. Where
trying it changed a decision, the section says what changed and why
(**Changed in implementation**). Stage 2 is implemented too, with Copy Settings
and New Develop Preset moved to the same list (§3F); Later is not started.

---

## 1. How it works today

These facts come from the code, not the screenshots. The design below builds on them.

- **The filmstrip bar has Copy…, Paste, Sync… and an Auto Sync switch.** The
  switch renames Sync… to **Auto Sync**.
- **With Auto Sync on, clicking the button pushes straight away.** It runs a full
  Synchronize: every checked group goes to every other selected photo, not only
  the groups you just changed. No dialog opens. The label reads like a mode
  indicator, but the button overwrites a lot.
- **Auto Sync is a filter, not a mirror.** Each edit to the open photo sends only
  the groups it changed, and only those in the sync scope. Exposure or White
  Balance can stay per-photo while the look is shared. Lightroom has no such
  filter; this is the strength to keep.
- **The scope is hidden and tied to other things:**
  - The scope is "the groups Synchronize applied last time". Until Synchronize
    has been run once, it silently uses Copy Settings' groups.
  - The only way to change the scope is to run a Synchronize. The dialog can't
    save the checklist without also writing to the selected photos.
- **Auto Sync stays on across launches.** It turns into writes as soon as two or
  more photos are selected, and the only sign is the small switch. Turning it on
  or off only shows a note that disappears.
- **Auto Sync only works in Develop.** The Library has its own Sync Settings
  button and no Paste.
- **Paste applies to the open photo only** while Auto Sync is off, even when
  other photos are selected. People coming from Capture One (or Lightroom's
  cloud app) expect Paste to apply to the whole selection, and think it's broken.
- **With Auto Sync on, Paste reaches the other selected photos only in part.**
  Paste is an ordinary History step, so Auto Sync takes it like any other edit:
  only the pasted groups that are also in the sync scope get to the other
  photos. With Exposure left out of the scope, pasting a look that includes
  Exposure changes it on the open photo only, with no sign that the others
  differ. (Read from the code, not yet tested.)
- **Undo is already one step:** a synced edit and what it wrote to the other
  photos are undone together.

## 2. Stage 1: separate the scope from the push, and show when Auto Sync is armed

### A. Split button in the filmstrip bar

Use the split button pattern already used for Before/After.

- **Main part: turns Auto Sync on and off,** and nothing else. It never pushes.
  - Off: `○ Auto Sync`, an empty ring.
  - On, with targets: `● Auto Sync · 5`, a filled accent dot and the number of
    other photos it will write.
  - On, without targets (fewer than two photos selected, or the open photo not
    in the selection): on, but quiet (no count, grey dot).
  - The button is only as wide as its label.

  **Changed in implementation:** the off state was first a sync icon and the on
  state a dot, which didn't read as one switch in two states. Both are now a
  status light, a ring when off and filled when on. The button was also wider
  than its text, sized for its longest label; it now fits the label shown.
- **Arrow: opens the Sync Scope popover,** whether Auto Sync is on or off.
- **⌘⇧S opens the popover,** matching Lightroom's Sync… habit.

### B. Sync Scope popover (replaces the Synchronize Settings dialog)

- Anchored above the bar, with no dimmed backdrop, so the photo stays in view.
  It is attached to the control that opened it, framed like a menu, and opens
  at once with no fade, as Before/After's drop-down does.
  On a 14" MacBook, in a window that isn't full screen, there is room for it.
  When the space above the bar is shorter than the list (a smaller window, or a
  display scaled to show more), the list scrolls and the footer with Sync Now
  stays in view. People already scroll a lot through the edit panel, so that's
  expected.
- **One scope, owned by Sync.** It's used both by Auto Sync and by Sync Now. It
  no longer comes from Copy Settings' groups. Until the user changes it, it
  starts from Lightroom's Synchronize Settings default (to be checked against
  Lightroom before implementing), which leaves out photo-specific settings such
  as Crop, Spot Removal and Masks.
- **Changes are saved as you make them; there's no Cancel.** Clicking outside
  or Escape closes the popover and keeps the changes.
- **Footer:** a plain **`Sync Now · 5`** button, on the side nearest the
  control that opened it (bottom left in Develop, under the arrow; bottom right
  from the Library's Sync Settings…). It applies the whole scope once, closes
  the popover and shows a note (Undo is one step). It's disabled with a short
  reason beside it: "Select other photos to sync to", "Check a setting to sync"
  or "Wait for the current batch to finish".
- **Quiet once synced:** after Sync Now has written every photo, "In sync"
  shows beside it, and the Library's Sync Settings… loses its accent. The note
  goes and the accent comes back once the open photo's edit, the scope, the
  selection, or a saved edit of the source or a target changes (an edit, Undo, the catalog read again). Only
  what Sync Now wrote is remembered: comparing every photo's settings would
  mean decoding the unedited ones, so photos that already match without having
  been synced still show it as active. It stays enabled, as photos can change
  where the app can't tell.
- **Empty scope:** Auto Sync can't be turned on, and says why.
- **The default scope** is Paste's default without Crop. It has not been checked
  against Lightroom's Synchronize Settings default yet.

**Changed in implementation:**

- The intro line, the footer's Auto Sync switch and the bar's status (§2C) all
  explained sync again in another place. Well-named controls need less, so they
  are gone; the bar's button is the one Auto Sync switch.
- Sync Now moved from the bottom right, far from the pointer, to beside the
  control that opened it. The popover is mostly for configuring the scope, so a
  one-off sync isn't its single goal, and the usual "primary action at the
  bottom right" doesn't apply.
- The popover first used egui's popup, which faded in and floated apart from
  its button. It is now drawn as an attached menu.
- Sync Now was an accent button at dialog size, labelled `Sync Now to 5
  Photos`. That made it the loudest thing in the popover, though the popover
  is mostly for the scope and Sync Now is a one-off beside Auto Sync. It is now
  a plain button the size of Check All, labelled `Sync Now · 5` as Auto Sync's
  button below it is, with what it does in its hover tip.
- Renaming Sync Now to "Apply Now" was tried, since "sync" can read as ongoing,
  and "Paste" considered. Paste would blur two different things (the copied
  settings under Copy's choices, against the open photo's settings under the
  sync scope). The name went back to Sync Now, which matches Auto Sync and
  Lightroom.

Stage 1 keeps the current list (sections and checkboxes, including the existing
partly-checked parents). Redesigning the contents is Stage 2.

### C. Show where Auto Sync writes

- **Filmstrip:** while Auto Sync is on and has targets, mark the other selected
  thumbnails as linked to the open photo: a short accent line along the bottom
  edge of each linked card, below its flag and stars, in the accent of the Auto
  Sync button's light. The open photo gets no mark; its lighter card already
  marks the source. This builds on the marks this branch already adds to
  photos a batch is writing, so there are two states: linked (will be written)
  and writing.
- **Status:** the button's count (`Auto Sync · 5`) replaces the note that
  disappeared.

**Changed in implementation:**

- A sync icon on each linked thumbnail read as "waiting to be synced", the way
  cloud apps mark files not yet uploaded. It was dropped.
- Accent outlines around the linked thumbnails replaced it, but they were heavy
  and made the open photo look less important than the others, even with a
  stronger outline of its own. They became the short underline.
- Photos being written showed a spinner over a darkened thumbnail. With Auto
  Sync on, one slider drag set every selected card spinning, which was far
  louder than what it said. The underline now carries all three states, told
  apart by tone and length, not by hue, so the interface stays neutral beside
  the photos. The lines that stay while Auto Sync is on are grey, a step
  darker or lighter than their card: a longer one under the open photo as the
  source, shorter ones under the linked photos. The accent, which elsewhere
  means something is on, marks only a write under way: a photo whose thumbnail
  doesn't show its edit yet gets the accent line, and the open photo's line
  turns to the accent with it. An accent line pulses slowly, every card in
  step, only once it has waited 0.6 s, so quick writes don't flicker and only
  slow ones move. The open photo never gets the updating line in Develop: the
  viewport already shows its edit. The Library grid uses the updating line too,
  for Sync Now and Paste.
- The bar's `14 settings → 5 photos` status repeated the button's count and was
  dropped.

### D. Auto Sync across launches

Auto Sync stays on across launches, as it does today. Someone who syncs bursts
every day leaves it on deliberately, and it writes nothing until two or more
photos are selected. The risk is a forgotten mode that looks idle while it's
armed, and §2A and §2C address that: quiet while it has nothing to write, obvious
(the light, the count and the linked thumbnails) once it does. If those signals don't ship with
Stage 1, Auto Sync should start off at each launch instead.

It doesn't turn off when the selection drops to one photo: that would be annoying
when changing the selection.

### E. Paste goes to every selected photo

Paste writes to every selected photo, in Develop and in the Library, whether or
not Auto Sync is on. That's how selection works in most software, and it's what
Adobe chose for Lightroom, its newer app: Paste Edit Settings applies to every
selected photo ([Lightroom][lr-paste]). Capture One does the same. Only Lightroom
Classic still pastes to the open photo alone, in Develop with Auto Sync off
([Lightroom Classic][lrc-paste]). We follow Lightroom there, not Lightroom
Classic.

- **Paste carries everything Copy chose.** The sync scope doesn't filter it a
  second time. That also removes today's partial Paste with Auto Sync on.
- **The label shows how many photos it writes** (`Paste to 5`), so selecting
  photos only to compare them doesn't paste to them by surprise.
- **One Undo step** takes back the whole Paste.
- **The Library gains Paste,** applied to the selection, with ⌘⇧V. It sits
  beside Sync Settings… at the foot of the right panel, as a secondary button so
  Sync Settings… stays the one accent button. Sync Settings… opens the same Sync
  Scope popover.

[lrc-paste]: https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/develop-module-options.html
[lr-paste]: https://helpx.adobe.com/lightroom/desktop/edit-photos/edit-photos.html

## 3. Stage 2: make the scope readable at a glance

**Status:** implemented on `claude/sync-thumbnail-refresh`. Where trying it
changed a decision, the section says so (**Changed in implementation**).

### What's wrong with the list today

Drawn at 1100×820 with Auto Sync armed (`sync-scope-armed`):

- **38 rows, all alike.** Sections and the settings under them share one size,
  weight and tone. Nothing stands out, so finding what's left out means reading
  every row.
- **Checked and unchecked look almost the same.** The tick is thin and an empty
  box nearly disappears on the popover's background. Crop and Spot Removal &
  Masking, both unchecked, read as checked at a glance.
- **The sections don't match the inspector.** Basic's settings are spread over
  White Balance, Basic Tone, High Dynamic Range, Presence and Treatment &
  Profile. Negative Conversion comes first, though the inspector puts it last.
- **In a short window the list is cut off with no sign of more.** At 480 px tall
  only White Balance to Black Clipping and Detail to Lens Corrections show.
- **Check All and Check None are the loudest buttons,** larger than Sync Now.
  Check All also checks Crop, Spot Removal and Masks, which is rarely meant.

The scope people actually use is "everything except a few": a shared look with
White Balance or Exposure kept per photo. The design is built around showing
those exceptions.

### A. Group by the inspector's panels

The scope lists the inspector's panels, in its order, with each setting under
the panel where it's edited:

| Panel | Settings (Lightroom's labels, inspector order) |
|---|---|
| Basic | Treatment & Profile, High Dynamic Range, White Balance · Exposure, Contrast, Highlights, Shadows, White Clipping, Black Clipping · Texture, Clarity, Dehaze, Vibrance, Saturation |
| Tone Curve | (one setting) |
| Color Mixer | Color Adjustments, Black & White Mix |
| Color Grading | (one setting) |
| Detail | Sharpening, Luminance Noise Reduction, Color Noise Reduction, AI Denoise |
| Lens Corrections | Lens Profile Corrections, Chromatic Aberration, Lens Vignetting |
| Transform | Upright Mode, Upright Transforms, Transform Adjustments |
| Effects | Post-Crop Vignetting, Grain |
| Calibration | Process Version, Calibration |
| Filters | (one setting) |
| Negative | (one setting) |

Then, set apart under a **Tools** heading with its own checkbox, what's edited from the tool rail:
**Crop, Spot Removal, Infrared Dust Removal, Masking.** These are all 38 groups,
each once.

- **The order is the inspector's,** as `Inspector::controls` draws it:
  Calibration comes before Filters, and Negative is last. The earlier draft
  listed Filters before Calibration; the code has it the other way.
- **Process Version goes under Calibration,** where Lightroom Classic shows
  Process. The inspector doesn't show it at all.
- **Basic keeps no Tone or Presence checkbox of its own.** A third level of
  checkboxes is too much for a popover. Its settings sit in three runs with a
  small gap between them (profile, HDR and white balance; tone; presence),
  matching the inspector's subheadings. Lightroom's Basic Tone checkbox, which
  cleared all six tone settings at once, is lost. That's acceptable: the
  common case is leaving out one or two settings, not all of tone.
- **The Tools heading isn't called "per-photo".** Infrared Dust Removal is
  shared across a roll and is checked by hand, as Paste does. The heading says
  where the settings are edited, which is the grouping rule for everything
  else too.
- **A panel with one setting is one row,** its checkbox labelled with the panel's
  name, as Tone Curve, Color Grading, Filters and Negative are.

### B. Fold each panel, and say what it leaves out

**Changed in implementation:** dropped, with §C. See the end of this section.

Each panel with several settings is one row, folded by default:

```
☑ Basic              Not White Balance, Exposure        ›
☑ Tone Curve
☑ Color Mixer
☑ Color Grading
☑ Detail
☑ Lens Corrections
▣ Transform          Not Upright Transforms             ›
…
☐ Tools
  ☐ Crop
  ☐ Spot Removal
  ☐ Infrared Dust Removal
  ☐ Masks
```

- **The summary names the exceptions.** All checked or none checked: no
  summary, the checkbox says it. Partly checked: whichever list is shorter,
  `Not White Balance, Exposure` or `Only Texture, Clarity`. When it doesn't fit
  on the row, it ends with `+2`. The summary is secondary text, right after the
  panel's name, so the eye goes down the names and catches the few rows with
  something beside them.
- **No `9/14` counts.** A count says something is left out but not what, so
  the user still has to open the panel. The summary says it.
- **The chevron opens the panel** and shows its settings, indented, one per row.
  Clicking the panel's name does the same; only the checkbox checks or clears.
  Several panels can be open at once. What's open is kept until the app quits,
  not across launches: the scope is what matters, not how it was last viewed.
- **A panel that's partly checked doesn't open by itself.** The summary already
  says what's different, and opening panels on their own would make the list
  jump each time the popover opens.

With every panel folded the list is 16 rows: 11 panels, and the Tools heading
with its four tools, which stay open. It fits
without scrolling in the 480 px window that cuts today's list off.

### C. One column, narrower

**Changed in implementation:** dropped for two columns. See the end of this
section.

The popover becomes one column about 340 px wide, down from two of 230 px with a
28 px gap (488 px). It covers less of the photo.

**Changed from the earlier direction:** a responsive grid with as many
columns as fit was suggested. Folding makes the list short enough for one
column, and in a grid an opened panel would push the panels after it into the
next column, so they'd move sideways when Basic opens. One column keeps every
panel where the user last saw it. It still scrolls when several panels are
open in a short window; then a fade at the bottom edge shows there's more, and
the footer with Sync Now stays in view, as in Stage 1.

### D. Make checked and unchecked differ at a glance

- **Unchecked rows are dimmed:** their label in a secondary tone, as the inspector
  shows a panel whose switch is off. Checked rows keep the normal text tone.
  The list then reads as bright (synced) and dim (kept per photo) before any
  checkbox is read.
- **Panel names use the strong tone, settings under them the normal one,** and
  open panels' settings are indented by the inspector's own indent.
- **The checkbox itself** is the shared one. If its unchecked state is too
  faint on the popover's background, fix the theme for every checkbox, not
  only here, in its own commit.

### E. Header and footer

- **Header:** `Sync Scope`, then on the right two small buttons, the size of
  Sync Now: **Default** and **Check None**. Default returns to
  `GroupSelection::sync_default` and is disabled while the scope already is
  the default. Check All is dropped: it would check the Tools too, and the
  Tools heading's own checkbox does that when it's meant.
- **Footer:** unchanged from Stage 1 (`Sync Now · 5` nearest the control that
  opened it, the reason beside it when it can't run, "In sync" once applied).

### F. Copy Settings and New Develop Preset

Copy Settings and New Develop Preset keep Lightroom Classic's sections for now
(`SettingGroup::SECTIONS`). Copy… sits beside Auto Sync's button, so the same
38 settings would be laid out two ways a click apart. If the panel layout works
for Sync, Copy Settings should follow in a later change, keeping its own default
and its own choices. New Develop Preset follows Copy.

**Changed in implementation:** Copy Settings and New Develop Preset followed in
this stage, once the panel layout had settled for Sync.

- **One list, three places.** The list, its heading's Default and Check None,
  the dimmed unchecked rows and the fade where it scrolls are one module,
  `group_checklist`, drawn by Sync Scope and by the Copy dialog. Sync Scope
  draws exactly as before. `SettingGroup::SECTIONS` and `section_checkboxes`
  are gone; nothing else used them.
- **What stays apart is what differs in use.** Copy is a one-off command, so it
  stays a modal dialog with Cancel and Copy, where Sync Scope is a popover kept
  as it's changed. Each keeps its own choice and its own default: Copy's
  `GroupSelection::default`, which leaves out Upright Transforms, Spot
  Removal, Infrared Dust Removal and Masking but keeps Crop; Sync's leaves out
  Crop too.
- **Check All is gone from Copy too,** for Default, as in Sync Scope. Check All
  checked the Tools, which is rarely meant; the Tools' own checkbox does that.
- **Copy is off while nothing is checked,** with "Check a setting to copy"
  beside the buttons, as Sync Now says why it can't run. Return doesn't copy
  then either. Copying nothing used to replace the clipboard with an empty
  Paste.
- **New Develop Preset leaves out what a preset can't hold,** as it did:
  Upright Transforms, AI Denoise, Infrared Dust Removal, and the Negative panel
  as a whole. Default and Check None judge only what's shown, so neither looks
  like it would change something hidden.

### G. How it's built

- **The grouping is a model fact,** so it lives in `rawmakase-model`: a `SettingGroup::PANELS` list of titled sections, each with its
  groups in inspector order, plus a mark for the Tools heading. The popover
  only draws it. Model tests check that `PANELS` holds every group exactly once,
  and that each group whose `SettingGroup::panel` is `Some` sits under that
  panel's section, so the list can't drift from the panel switches it carries.
- **The summary** (`Not …`, `Only …`, `+n`) is a plain function of a section
  and a `GroupSelection`, tested without drawing.
- **Nothing saved changes.** The scope is still the session's
  `sync_groups`, a set of groups; only how it's shown changes. Which panels
  are open is view state on `SyncScope` and isn't saved.
- **`section_checkboxes` stays for Copy Settings and New Develop Preset.**
  The popover gets its own row drawing for folded panels; it doesn't grow a
  mode flag on the shared function.
- **Shots** (extend `shots_of_the_sync_scope_popover`): the default scope;
  a "look only" scope with White Balance and Exposure left out (Basic's
  summary); Basic open; two panels open in the 480 px window (scrolling, with
  the fade); everything checked; an empty scope; Sync Now disabled with its
  reason; anchored at the Library's Sync Settings…; and the summary's `+n`
  with many exceptions. Pin with the AccessKit tree that a summary sits on its
  panel checkbox's vertical middle and that the footer stays inside the
  window when the list scrolls.
- **Behaviour tests:** clicking a panel's name opens it without changing the
  scope; its checkbox checks or clears all of its settings; Default restores
  `sync_default` and disables itself.

### Changed in implementation

- **No folding: every panel is open, in two columns.** Folded panels in one
  column (§B, §C) worked on their own, but the popover grows upwards from the
  bar it's attached to, so opening a panel moved every row above it, and
  folding it moved them back. With every panel open the popover keeps one
  size and nothing in it moves. There are 46 checkboxes, one fewer than
  Lightroom's sections gave, so two columns of the old width (230 pt) are about
  as tall as the old popover: Basic to Detail on the left, Lens Corrections to
  Negative and then the Tools on the right. Without folding the summaries had
  nothing to add, as every setting shows, so they went too; the dimmed rows
  show what's left out.
- **Rows are 20 pt,** the design system's list row, not 22 pt: at 22 pt the
  left column ran a row past the list at 1100×820.
- **The Tools keep Lightroom's label Masking,** not Masks, as every setting's
  label does.
- **Default is off while the scope is the default,** and Check None while it
  is empty, so neither looks like it would change something.
- **Every row is drawn the same way,** a checkbox without a label and the name
  beside it, which checks or clears it too. egui's labelled checkbox insets its
  box, which put the settings' boxes a few points off their panel's name.

### Not in Stage 2

- **Checking Lightroom Classic's Synchronize Settings default** against
  `sync_default` is still open from Stage 1. It changes the default, not the
  layout, and can land on its own.
- **Search or a filter box.** With folded panels the list is short enough to
  scan.

## 4. Later

- **Mark synced sliders in the inspector, very quietly.** For example, the slider
  handle looks slightly different when Auto Sync will carry its change
  (a ring instead of a filled dot), and panel headings get a small mark. Shown
  only while Auto Sync is armed. Clicking the mark to toggle the setting in or out
  of the scope could come after that.
- **Saved scopes, as Export's presets work.** Only if people ask for them, and
  only if it can stay simple: a menu at the top of the popover, not a second
  window.
