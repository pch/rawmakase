# Imported Lightroom camera and look profiles

RAWmakase renders with profiles from its own library and files the user explicitly selects. Proprietary profile assets are not shipped with the application; RAWmakase ships its own profiles instead (see [RAWmakase profiles](#rawmakase-profiles)). On macOS and Windows, the Develop **Profile** menu looks in the `CameraProfiles` folder of a local Lightroom or Camera Raw installation (see [Import files](#import-files) for where that is) for the current camera's Adobe Standard and Camera Matching profiles, and offers **Import Adobe profiles for this camera** when it finds some that are not imported yet. To decide whether to offer the button it only lists that folder's file names for the current camera; no profile is opened, parsed or copied until the button is used, and then the files are copied like any other import, except that a profile RAWmakase can't read (Camera Raw files HDR Camera Matching profiles alongside the others for newer bodies such as Nikon's Z 8) is skipped and named in the status line instead of failing the rest.

## Import and select

Resting the pointer on a profile in the Develop Profile menu for a moment shows the photo with it, as resting on a tile in the Looks tab does; the edit changes only when you click. The **Browse looks** button beside the menu opens the Looks tab, and folds it away when it already shows.

### Community camera profiles

RAWmakase knows of free camera profiles other projects made for 72 camera bodies
(Nikon 21, Canon 17, Fujifilm 13, Sony 13, Panasonic 3, Olympus 2, Pentax 2,
Samsung 1): 74 DCPs from [RawTherapee](https://rawtherapee.com) and
[ART](https://art.pixls.us), listed in the app's [catalogue](#camera-profile-catalogue).
These are camera color profiles, not film simulations or Adobe's profiles.

When a RAW photo of one of these bodies is open in Develop and still has the
profile its raw defaults gave it, a **Community** card appears under
**Basic › Profile**, as Lens Corrections offers Lensfun's profiles. It leads with
each profile for this camera: its name, who made it with a link to the exact file
at its pinned revision, and its terms (public domain or CC0, as the file itself
states; the file's own notice is in the hover text), then says what applying it
gives. Matching uses the catalogue shipped
with the app and the same camera rule as imported profiles, so another body's
profile is never offered or substituted. Rendered files (JPEG, TIFF and the other
rendered formats) and bodies the catalogue doesn't cover show nothing.

- **Download & Apply** downloads that exact file, checks it, adds it to your
  profile library and uses its **Color** (below) for this photo, or the file
  itself when it has a tone curve of its own: one History step, **Profile**, as
  choosing a profile in the menu is, at 100% Amount, with Temp and Tint and
  Treatment following the profile. Your other settings stay as they are.
- **Apply** appears instead when the exact file is already in your profile
  library, installed before or imported by hand; it uses it the same way, with no
  download.
- **Use for This Camera** replaces the card's button once a profile is applied, while
  the photo keeps it (in a list you asked for, in that profile's row): it makes the profile the camera's default in Preferences › Raw
  Defaults, so photos of that camera without an edit, and new ones, start from it.
  Photos with edits stay as they are. **Not Now** leaves it to this photo. The card
  doesn't ask where the click would change something else you chose: a default the
  camera has already, a preset as the default, a picture-style rule for the photo, or
  other cameras' defaults that are switched off.
- **Dismiss** hides the card for this camera, also after a restart (the session
  keeps the dismissed cameras). Other cameras keep theirs.
  **Profile › Show community profiles for this camera** brings it back for the
  session; the menu offers it only for a camera the catalogue covers.

The card stays quiet unasked when a profile was chosen by hand (the photo's
profile is not its raw defaults' one), when the photo uses one of these profiles,
or when Adobe's profiles for the camera are imported (Adobe Standard is listed):
Adobe's profiles take precedence. Adobe profiles that could be imported but are
not yet don't quiet it; the Profile menu offers both.
Only **Use for This Camera** changes what new photos start from; without it that
stays the raw defaults' choice (Preferences › Raw Defaults).

**Download & Apply** is the only thing that contacts the profile's host
(raw.githubusercontent.com). No photo, file path or metadata is sent. The download
uses the source's pinned commit, the exact byte count and SHA-256, then the DCP is
parsed and checked against the reviewed name, camera and notice, and installed
with the same validated, no-clobber importer as **Import profiles…**. The request
has a 30-second budget; a slow connection can import the pinned file by hand
instead (the card's source link). A failure says why and offers **Retry**; Cancel
stops a download before it is installed.

A download is a library operation: it carries on while you move to other photos.
When it finishes, profiles, raw defaults, preset support and Library previews
refresh exactly as after importing the same DCP by hand. Importing camera
profiles, LUTs or presets (which bring their looks) by hand waits for a running
download (the status line says so instead of dropping the files); lens profile
imports don't. The profile is applied
only to the photo it was asked for, and only if that photo is still open, its file
unchanged on disk, with the profile it had and no **Fit Camera Look** asked for
since; otherwise it is just installed and you can choose it in the Profile menu.
What is applied is the installed file read once and checked again as the download
was: a file put in its place before then is not used. **Apply** checks the
installed file the same way. The card says a profile is in use only when the photo
uses that exact profile, not another source's with the same name. A different file with the
same name in your profile library is never overwritten: the card says so, and
moving or renaming that file lets you download this one. Reopen the offer through
**Profile › Show community profiles for this camera** to recheck the library.
Profiles from two
sources for the same body (the EOS RP and EOS-1D X Mark III) have different
profile names, so an edit's XMP, which names its profile, tells them apart; a
second source's profile with the same name and camera as a listed one is
excluded.

#### Color, Standard and Flat

RawTherapee's and ART's profiles measure a camera's colour and leave contrast to a
later step of those programs: their tone curve is a straight line, so on their own
they render flat and dark. For each installed file that holds a catalogue profile's
exact bytes and has such a curve, the Profile menu lists three in a submenu of its
own, named after the profile and its source ("NIKON Z F (RawTherapee)"), beside
RAWmakase's other groups rather than under one group for all community profiles:

- **Color**: an all-rounder look over Standard: deeper, film-like shadows with a
  soft toe and little change above mid grey, slightly calmer colour throughout,
  most of all in skin, foliage quieter and warmer, skies a little deeper and away from
  violet, evenly lit skin close to the hue the profile measured,
  skin yellowed by shade or foliage (and straw, tan and wood of that hue) up to 2.5°
  back toward orange, a saturation roll-off near white, and Profile Amount (0–200%).
  Download & Apply and Apply use it.
- **Standard**: the same camera profile with the DNG default tone curve, the one
  RAWmakase Standard has, and nothing else changed. The curve
  replaces the file's in the profile itself, where the file's own curve applies,
  rather than as a look's curve, which applies later, channel by channel; and it
  is not a look, whose table would clip colours above white before Vibrance.
- **Flat**: the file as it is.

Elsewhere (the closed menu, Favorites, Raw Defaults) they read in full, "NIKON Z F
Standard (RawTherapee)", and the Looks tab shows each submenu as a section of its own.
Color is designed on its own. On 26 Nikon Z f and Fujifilm X-T2 photos it renders skin
and reds at about 91% of Standard's chroma and greens at about 94% (median CIELAB chroma). A
file with a tone curve of its own is listed at the top level as it is, alone, as
"NIKON Z F (RawTherapee)".

Standard and Color are named after the file, "NIKON Z F Standard" and "NIKON Z F
Color". XMP sidecars, presets and a camera's raw default (Preferences › Raw Defaults,
*Override global setting for specific camera*) name Standard as they name RAWmakase
Standard, and Color as a look over the file with a UUID made from the catalogue's
pinned SHA-256 of the file: the same file always gives the same UUID, and no other
file can. Both are built only from a file that holds the pinned bytes, so a name
always means the same rendering; a file that differs from them, even under the same
name, gets neither. The names are reserved: a LUT import or a rename in Manage Profiles
can't take one, a DCP or look named as one is refused at import and, if it is in the library
already, left out of the menu with the reason in its errors (a file under Standard's
name would otherwise change what presets and raw defaults that name it render), and
the catalogue refuses a profile named as another's Standard or Color. So a sidecar,
preset or raw default that names an unrelated profile of the user's by one of these
names no longer finds it, or finds the community one if that is installed; edits saved
in RAWmakase keep the profile they hold. Lightroom has
no community Color look, so an edit made with it opens there on the file itself, flat,
as one made with RAWmakase Color does on Lightroom's fallback.

### Import files

**Import Adobe profiles for this camera** in the Develop Profile menu and the Lightroom setup view find the profiles a local Lightroom or Camera Raw installed. On macOS they look in `/Library/Application Support/Adobe/CameraRaw`, then inside the Lightroom Classic app, where version 15 keeps them, and the setup view takes lens profiles from both; on Windows, in `C:\ProgramData\Adobe\CameraRaw`.

Use **Import profiles…** in the Develop Profile menu or **Import Profiles…** in Preferences. Select one or more `.dcp` / `.xmp` files, `.cube` or HaldCLUT `.png` LUTs (see [.cube LUTs](#cube-luts)), or folders holding them. **Import LUTs…** in the Profile menu and **Import LUTs…** in Preferences import LUTs only, asking first which color space they expect ([below](#cube-luts)); a folder chosen there gives its `.cube` files and HaldCLUTs and leaves the DCPs and look XMPs beside them, which LUT packs often ship, to **Import profiles from folder…**. For Adobe Color and the other Adobe Raw looks, import both the camera model's **Adobe Standard DCP** and the desired **XMP look profiles**. You can select these together or import the DCP first. Missing dependencies produce an error; another camera's profile is never substituted. A preset import in the Presets panel also imports the look XMPs among its files, so a preset pack shipped with its looks needs one import ([XMP presets](xmp-presets.md)).

The CLI uses the same importer:

```sh
rawmakase import-profiles '/selected/Fujifilm X100F Adobe Standard.dcp' '/selected/Adobe Color.xmp'
rawmakase import-profiles '/selected/Film LUTs'
rawmakase import-profiles --lut-space prophoto-rgb '/selected/ProPhoto LUTs'
```

It prints a line for each LUT and for each file it could not import, and fails when any file was not imported or nothing was found. `--lut-space` (`srgb`, the default, `adobe-rgb`, `display-p3`, `prophoto-rgb` or `rec2020`) is the color space the run's LUTs expect ([.cube LUTs](#cube-luts)); DCPs and XMPs import as they are.

Selected files are validated and copied into `camera-profiles` under RAWmakase's application data directory (`~/Library/Application Support/RAWmakase` on macOS, `$XDG_DATA_HOME/rawmakase` on Linux). An identical reimport is harmless. A different file with the same filename is reported instead of overwritten. The entire selection is validated before copying starts. Source files remain unchanged.

Importing does not change the current edit. Choose the imported look in **Profile**. New unedited photos prefer a compatible imported Adobe Color, then imported Adobe Standard, then a DNG's embedded profile, then RAWmakase Color. Saved edits retain their profile (a catalog stores each one once and its edits name it by content, so removing or updating the file changes no edit) and previous rendering flags, so edits made before RAWmakase Color existed keep LibRaw's camera matrix with the DNG default tone curve (engine 4, see [color-pipeline.md](color-pipeline.md)).

### Manage the library

**Manage Profiles…** in the Develop Profile menu, and in Preferences under Camera profiles, lists every file in the profile library, whatever camera it is for, under the Profile menu's groups: camera profiles, looks without a group and files that can't be read at the top, then each group of looks. A filter finds a name or group.

- **Rename…** a look (an imported LUT, or any other look file in the library). Only its `crs:Name` changes: its UUID, group, tables and settings, and its file name, stay. A name another profile in the library has is refused, as are RAWmakase's own (RAWmakase Standard and Color, Camera Look (fitted)) and Adobe Standard and Adobe Color, which Lightroom edits fall back from by name.
- **Move to Group…** one or more looks, to an existing group or a new one; an empty group takes them to the menu's top level. **Rename Group…** moves every look of the group to the new name. Only `crs:Group` changes. The library is still one flat folder: groups are in the files, not folders.
- **Move to Trash…** any files: camera profiles, looks and files that don't read. They go to the system's Trash (Recycle Bin on Windows), never deleted outright; a volume without one says so and keeps the file. Removing a DCP lists, before it goes, the camera looks (Adobe Color and the other Adobe Raw looks over Adobe Standard) it leaves without their base profile.
- **Show in menu**, beside each group, hides the group from the Profile menu without removing it, as Lightroom's Manage Profiles does; **Show All Groups** brings every hidden group back. The star beside a profile adds it to **Favorites**, listed first in the Profile menu (a hidden group's favorites included), as well as in its place. Both are kept in the session, not the files: favorites by a look's UUID, so a renamed look stays a favourite, and hidden groups by name, which **Rename Group…** carries over.

Camera profiles keep their names: a DCP's name is in its binary data, and looks name the DCP they go over. Adobe's looks (their copyright is Adobe's) keep their names and groups too, as Lightroom edits name them; both can still be moved to the Trash.

None of this changes an edit. Every edit holds the profile it uses, and its look's settings are stored in the catalog, so a renamed, moved or removed file changes no edit, render or export, nor the look an export or preset writes for it; an edit made before a rename keeps the old name in its profile. A preset, raw defaults or sidecar that names a look by its old name finds the renamed look by the UUID it carries (Lightroom writes it with the look; so does RAWmakase), and is not reported as using a stand-in. A preset that names a removed look reports it missing, as one whose look was never imported does. A renamed LUT's cube imported again is recognised as already imported, under the new name.

Changes run one at a time in the background. They wait for an import or a community profile download to finish (the window says so), and an import, a download or **Import Adobe profiles for this camera** waits for a change, also after the window is closed. A move that fails partway says how many looks it moved. After each, the open photo's profiles, raw defaults, preset support and Library previews refresh as after an import.

Lightroom Classic has no rename for profiles or groups: there, Manage Profiles hides groups, the star makes favorites, and user-installed profiles are removed by deleting their files.

## Camera-profile catalogue

The catalogue is data in [`data/camera-profiles`](../data/camera-profiles), read
by the model's `camera_profiles::catalogue`; no profile files are in the repository
or the app.

- `sources.toml`, hand-written and reviewed: each source's stable id, name,
  homepage and credit, its GitHub repository and the full commit the files are
  downloaded from, the directory they are in, and the repository's own license
  for reference.
- `catalogue.toml`, generated: one entry per profile with a stable id
  (`<source>/<slug>`), its file, the name it installs under, the DCP's camera,
  name and copyright notice verbatim, the terms that notice states, its size and
  SHA-256, and `own_curve` where the DCP's tone curve isn't a straight line, so it
  comes [as it is](#color-standard-and-flat), without Color and Standard.
- `excluded.toml`, generated: every other DCP at those revisions, with why it is
  left out.

**What is listed.** A DCP is listed only when RAWmakase's importer supports it and
its own notice dedicates it in a wording reviewed word for word
(`Terms::of_notice`): `public domain`, or a CC0 dedication (`CC0`, `CC0 1.0`,
`RawTherapee CC0`). A notice that only mentions one grants nothing. A source
repository's license is not taken as a profile's license, and an embedding policy
is not a copyright grant. At the pinned revisions (RawTherapee `b2ee504c`, ART
`1ff135df`; 161 and 160 DCPs) that lists 55 of RawTherapee's and 19 of ART's that
RawTherapee doesn't have. The 247 others are excluded: 118 whose
notice is a bare copyright (“Copyright Maciej Dworak”, “Maciej Dworak”), 9 more
with another notice that grants nothing (“Copyright Dr Slony”, “RawTherapee”, the
DCamProf “creator of this profile” notice), 2 with no notice, 67 matrix-only
profiles the importer can't read yet, 49 byte-identical copies in ART of files
listed from RawTherapee, and ART's X-T4 and K-50 profiles, which share their
profile name and camera with RawTherapee's. This is why RawTherapee's own X-T20 profile (the one an
earlier draft pinned at `eacfa93e`), and its X-T1, X-T10, X-Pro2, X-S1, X-E1,
X-E2, X100S, X100T, GFX 50R and FinePix F600EXR profiles, are not offered; ART's public-domain X-T2, X-T20
and X-T30 profiles are. Excluded profiles can be listed once their authors state
terms that allow it.

**Regenerating.** Check out each source at its pinned revision (a sparse checkout
of the DCP directory is enough), then:

```bash
cargo run -p rawmakase-model --example profile_catalogue -- generate \
    rawtherapee=<checkout>/rtdata/dcpprofiles art=<checkout>/data/dcpprofiles
```

It parses every DCP with RAWmakase's own reader and writes both generated files
deterministically (sources in `sources.toml`'s order, files by name, the first
source's copy of identical bytes or of a profile name and camera, a file name two
profiles share given its source's name). `check` instead of `generate` fails if the checked-in files differ.
Review the whole diff, including the exclusions, as one change.

**Checks.** CI parses the shipped catalogue in the model's unit tests with no
network: pinned 40-hex revisions on `https://github.com/` only, safe file names
that can't escape the library, unique ids, install names and digests, sizes within
16 MB, terms matching each notice, and each profile matching its own camera and no
other body's. Two opt-in audits use the real files: the ignored model test
`pinned_checkouts_regenerate_the_shipped_catalogue_and_install` (set
`RAWMAKASE_PROFILE_SOURCES=rawtherapee=<dir>,art=<dir>`) regenerates both files from
local checkouts and installs every profile into a temporary library; the ignored
app test `published_catalogue_files_match_their_pins` downloads every profile from
its pinned URL (about 5.9 MB) and verifies it as a download is, and checks each
source's license link. Neither runs in CI. The app never fetches catalogue updates:
a new profile ships only in a reviewed `catalogue.toml`.

**Adding a source.** Add it to `sources.toml` with its full commit, check that its
files' own notices really state their terms, regenerate, and add it to
[dependencies](dependencies.md) as the sources there are. Profiles made for
RAWmakase belong here too: commit the DCPs to this repository under
`data/camera-profiles/<source>/` with their terms in their notice, then, once
merged, add a source for this repository pinned to that commit and regenerate. The
schema needs nothing else for them.

## RAWmakase profiles

Two profiles of our own are listed for every camera with a color matrix, with no files to import (and the [Fuji-ish film looks](#fuji-ish-film-looks)). They follow Adobe's two layers: a per-camera base and a camera-independent look.

- **RAWmakase Standard**: the camera's color matrix (the decoder's, or the D65 matrix of a DNG's own profile) with the DNG default tone curve. Inverting a 3×3 `ColorMatrix` without a measured `ForwardMatrix` can drive narrowband LED colors negative in linear ProPhoto RGB, which independent per-channel clipping twists toward blue/cyan. To avoid that, RAWmakase Standard, RAWmakase Color and looks layered on RAWmakase Standard project negative linear ProPhoto samples back along the ray toward achromatic (`max(R, G, B)`) until the smallest channel reaches `0`. In-gamut colors are untouched and exposure linearity is preserved. "Default (camera matrix)" stays in the Profile menu as the entry for no profile and renders through the unadjusted DNG ColorMatrix path.
- **RAWmakase Color**: a look on top of Standard, as Adobe Color is on Adobe Standard. A mild contrast curve and a few smooth hue, saturation and brightness shifts (reds, skin, yellows, foliage, aqua, sky), plus a slight saturation roll-off near white. Neutrals stay neutral. The table is generated from the parameters in `crates/rawmakase-model/src/camera_profiles/open.rs`, not stored or derived from Adobe data.

Both are kept with the edit like any other profile (stored once in the catalog, named by content), so later changes to the look's own parameters don't change existing edits. Engine-level behavior, such as the hue-preserving gamut clamp above, still applies to existing RAWmakase Standard and Color edits because every saved edit renders with the current engine ([color pipeline](color-pipeline.md)). The look was tuned conservatively and has not yet been compared with Camera Raw renders; measured base profiles (ColorChecker shots per camera) can replace the matrix later without changing any preset.

## Fuji-ish film looks

The original fifteen looks measured from a Fujifilm X100F's film simulations are built in for every raw photo with a color matrix, whatever its camera, and listed in the Profile menu's **Fuji-ish** group: Provia-ish, Velvia-ish, Astia-ish, Classic Chrome-ish, Pro Neg Hi-ish, Pro Neg Std-ish, Monochrome-ish with its +Ye, +R and +G filters, Acros-ish with the same three, and Sepia-ish (`camera_profiles::film_looks`, from `assets/looks/fuji-ish`). They are named after the camera settings they resemble; they are not Fujifilm's, and each look's description says so.

- **How they were measured.** The X100F develops a RAF sent to it over USB (its **USB RAW CONV.** mode) with its own processor. A raw file it shot was filled with 35,937 flat patches, a 33 × 33 × 33 grid of white-balanced camera RGB, divided by the camera's measured vignetting correction, and developed in every film simulation at neutral settings (DR100, tones, Color and sharpening at 0, grain and Color Chrome off). The patches were run through RAWmakase's own scene stage and the [Camera Look](#camera-look-fitted) solver fitted a 72 × 8 × 8 HSV table and a tone curve to the camera's colors, with near-neutral patches weighted up as real photos are mostly near neutral. The black and white looks use a table that takes saturation to 0 and scales each cell's value (the color filter); Sepia-ish adds red, green and blue curves for its tint. The capture and fitting tools are in `scripts/film-looks`.
- **Their base.** The X100F develops white-balanced camera RGB consistently under tungsten and daylight: its tungsten and daylight renders of the same white-balanced patches are 0.03 ΔE00 apart. RAWmakase Standard adapts the chosen white by Bradford instead ([color pipeline](color-pipeline.md#white-balance)), which under tungsten moved the looks 2.5–4.4 ΔE00 (median) from the camera. So the looks go over RAWmakase Standard with its D65 forward matrix kept for every white; Temp and Tint still read through its color matrix. Under tungsten the X100F looks stay within 0.3–0.9 ΔE00 of the camera on the patches.
- **Accuracy on the X100F.** Rendered by `rawmakase render` and compared with the camera's own conversions of 16 photos (CIEDE2000 at 375 pixels, median of each photo's median): 0.77–0.99 for the color looks, 0.56–1.00 for black and white and 0.99 for Sepia-ish (the worst photo 1.53, 1.89 and 1.46), where RAWmakase Standard alone is 1.6–4.5, 8.4–9.0 and 20.9. The rest is mostly at edges, where the camera demosaics and sharpens differently.
- **Other cameras.** The looks' color carries over: on other Fujifilm bodies' own film-simulation JPEGs their chroma is within 3–5% (an X100V's Velvia: 2.1 ΔE00, Standard 5.1). How far a body's JPEGs lift the raw data does not: against 35 raw.pixls.us files and two of the X100F's own, from 26 Fujifilm bodies shot with a film simulation at neutral settings, some bodies' JPEGs sit 0.1–0.4 EV above the X100F's for the same baseline exposure (an X-T5 0.25, an X-T30 II 0.4), others within 0.07 EV (X100V, X-T2, X-T4, X-T20, GFX). The looks add the measured offset for the 16 bodies in [`film_looks::EXPOSURE`](../crates/rawmakase-model/src/camera_profiles/film_looks.rs), which brings them 0.3–2.9 ΔE00 closer to their JPEGs (an X-T5 from 4.3 to 2.8, an X100VI from 4.4 to 2.1); other cameras take none. Most bodies were measured on one or two photos. The offsets sit on top of the camera table's baseline exposure, so when a body's baseline changes its offset moves the other way by as much: after the 2026-12-04 recheck of the fitted baselines the X-T30 II's is 0.25 and the X100VI's 0.2. The offsets were measured on raw files: a DNG keeps its own BaselineExposure under them, as under RAWmakase Standard, so a converted DNG whose tag differs from the camera table's differs by as much under the looks too. On other makes the looks render cleanly, but a camera's color matrix places saturated colors differently from a Fujifilm's, and the look magnifies the difference. A body measured against a Fujifilm on a chart shot by both under the same light takes a correction to its forward matrix that keeps white ([`film_looks::MATRIX`](../crates/rawmakase-model/src/camera_profiles/film_looks.rs)). So far that is the Nikon Z f, measured with [Gerard Needham's free X100VI and Z f chart raws](https://gerardneedham.com/en-au/products/fujifilm-astia-for-nikon-zf-free-profile-lut-and-raw-chart-files) (869 patches at five exposures, the X100VI in Astia): Astia-ish on the Z f went from 2.4–3.0 to 2.1–2.6 ΔE00 (median) of the X100VI's own HEIFs, and from 1.3–1.8 to 1.0–1.2 of Astia-ish on the X100VI's raw files.
- **X100VI additions.** Classic Neg-ish, Eterna-ish, Eterna Bleach Bypass-ish, Nostalgic Neg-ish and Reala Ace-ish were measured with an X100VI (firmware 1.32, fixed 23 mm lens). Each uses the same 35,937 synthetic patch inputs. Classic Neg-ish and Nostalgic Neg-ish use red, green and blue curves to reproduce the camera’s grey tint. Bleach Bypass uses the measured grey ramp to set its shared tone curve. Five scenes were developed on the camera in all five simulations, and each look was also checked against one matching as-shot ISO 6400 RAF. Across the six comparisons per look, median ΔE00 at 375 pixels was 2.13 for Classic Neg-ish (Standard 4.30), 1.32 for Eterna-ish (3.95), 1.86 for Eterna Bleach Bypass-ish (5.59), 1.83 for Nostalgic Neg-ish (4.95) and 1.43 for Reala Ace-ish (3.99). The worst scores in the same order were 3.02, 1.67, 2.73, 3.81 and 1.68.
- **Rendering settings.** Fujifilm's Highlight and Shadow Tone and Color settings, DR200 and DR400 are not part of the looks; RAWmakase's own controls apply over them. Grain is a preset: **Grain › Fuji-ish Weak** and **Fuji-ish Strong** (Amount 13 and 25, Size 0, Roughness 50) match the X100F's Grain Effect, a fine luminance noise added after the tone curve.
- **Black and white.** The Monochrome, Acros and Sepia looks turn the photo grey through their own table, with the camera's color filter in it, so the photo's Treatment stays Color: Black & White would mix the colors again with RAWmakase's own weights before the table and lose the filter.
- **Lightroom.** Sidecars and presets write a look as for any other ([Writing looks out](#writing-looks-out)), naming RAWmakase Standard as its base, which Lightroom doesn't have, so it falls back.

## Camera Look (fitted)

A profile fitted to one photo's embedded JPEG, the maker's in-camera rendering (`rawmakase_decode::camera_look`, built by `camera_profiles::fitted`). **Profile → Fit Camera Look** fits the open RAW's (a few seconds, off the UI thread) and uses it at 100% as one History step; a profile chosen while it runs wins, and a refusal says why in the status line. `rawmakase fit-look [--report] [--drop-matrix] <raws…>` fits and scores it from the command line and saves nothing.

- **The default for photos without color data.** A photo with no color matrix (no camera table row, none in the file or its maker notes), no embedded profile and no imported camera profile for it (`fitted::eligibility` is `Absent`) starts from its fitted look rather than camera RGB through the identity matrix. Every other photo is unchanged: invalid or doubtful matrices, unreadable or foreign embedded profiles and photos the user imported a DCP for (any name) keep today's default, and can still fit one from the menu. `camera_look::with_default` adds the fit to the photo's profile list, and the default picks it only when nothing else applies, so Develop, Reset, the Library, preview builds, Reference View, export, Sync and `rawmakase render` start the same. It is fitted once per file and build: the fit cache (`camera-look/` beside the decode cache) keeps the result, or why there is none, by the file's content identity, `FIT_VERSION` and the build; a cancelled or failed fit is neither used nor kept. One caller fits a file at a time where waiting is safe: another for the same file waits for that fit and takes its result from the cache, giving up if its own job is cancelled. A caller on a Rayon thread (the Library's edited previews, Standard preview builds, export) never waits, and fits the file itself: while a fit waits on its pool's work, a thread running part of it may take the next job, which would wait for the fit in turn. The Library renders one file at a time, so a photo's virtual copies still share one fit. Export runs a few photos at once, so two virtual copies under way together may each fit the file, to the same result. Unedited previews follow the profile library's fingerprint, so importing a profile rebuilds them.
- **Saved and moved whole.** The recipe embeds the profile like any other. XMP sidecars and presets write `CameraProfile` (the base) and `Look` as for RAWmakase Color, plus `rawmakase:FittedProfile`: the whole profile, versioned (`v1:`), as zlib in Adobe's base 85, about 100 KB; a JPEG export carries it in Extended XMP. Reading it checks the version, the size (1 MB), its UUID against its content's hash and the camera, and uses it before any profile of the name; a missing, damaged or foreign one is refused and reported, never refitted. Presets keep it under Treatment & Profile and refuse other cameras. Sync and Copy copy the source photo's fit, never a same-named one of the target. Lightroom sees unknown profile and look names and falls back.
- **White balance under a fitted matrix base** is relative to the white as shot (As Shot reads about 6500 K). As Shot, Auto, the selector and Temp and Tint work; the WB menu's named presets are disabled for it. XMP gets the Temp and Tint the base computes, which RAWmakase reads back to the same multipliers; they mean nothing in Lightroom for such a camera.

- **Representation.** A complete `CameraProfile`, built as RAWmakase Color is, so no recipe field is new: a base and the look "Camera Look (fitted)" over it, a 72 × 8 × 8 HSV table (value sRGB-encoded) and a tone curve, with Profile Amount (0–200%). With a usable color matrix (the camera table's or a DNG's own ColorMatrix, never a DNG's embedded profile) the base is RAWmakase Standard. Without one it is "Camera Matrix (fitted)": a fitted forward matrix, a color matrix derived so the as-shot neutral reads as D65 (white balance is then uncalibrated: As Shot reads about 6500 K whatever the light), and the ACR3 tone curve. A black and white JPEG gets a curve alone and `monochrome`. The look the camera names for its JPEG (a Fujifilm film simulation, Sony Creative Style or Color Mode, Nikon Picture Control, Canon Picture Style, Olympus / OM System Picture Mode, or Pentax / Ricoh Image Tone) travels with it and is in its menu title, "Camera Look (fitted): Classic Chrome"; a fit is faithful to that look, so a Neutral or low contrast JPEG makes a flat one. The look UUID is the MD5 of the profile's versioned canonical serialization without it, so a fit never changes; fitting again makes a new profile. `Camera Look (fitted)` is per-photo and is never offered or resolved as a reusable Raw Default or Picture Style default (`docs/xmp-presets.md#raw-defaults`).
- **Preview.** Only the largest embedded JPEG, at least twice the proxy's 192 pixels, whose color space is stated: an ICC profile, else EXIF ColorSpace 1 (sRGB), else ColorSpace 0xFFFF with interoperability index R03 (Adobe RGB), else the maker notes' (Nikon's ColorSpace, which their EXIF lacks, and Olympus's CameraSettings ColorSpace), else sRGB for a DNG Google's HDR+ wrote (Software "HDR+ …": Pixel phones and Google Camera ports), whose bare JFIF preview states nothing but matched Pixel renders better as sRGB than as Display P3. JPEG XL previews and DNGs written by Adobe software (their previews are Adobe's renders) are refused. A preview of another aspect ratio than the photo's default crop is cut centrally to it first: cameras that crop to an aspect ratio embed either the whole frame (Canon) or the crop letterboxed (Panasonic).
- **Pairs.** The photo's stages are taken at four times the proxy's size and reduced in boxes, and its renders, which only judge a look, come from a small copy (brought to the stages' size before the boxes, when the copy's whole-pixel crop leaves a render a pixel off it), at its default crop and orientation, white balance as shot, with the camera's built-in lens correction (which its JPEG has) and no lens profile, whatever the user's defaults. The JPEG is aligned on it (scales 0.97–1.03, and, when those are not enough, radial distortion for a lens the camera corrects in its JPEG and the file has no correction for, shifts of 2 proxy pixels; in high-passed log luminance the centre must correlate at 0.8 and each quadrant at 0.45, or all at 0.85 where the matrix is fitted too; once the lens is searched the scale may reach 0.88–1.12) and box-reduced to the same pixels. Not learned from: pixels the sensor clipped (0.99 of white, before highlight reconstruction, through the same geometry), JPEG channels at the encoding's ends, strong edges (a 3 × 3 step of 0.3 in encoded luminance, so that the small steps of shadows still count) and the corners beyond 0.85 of the half-diagonal. A third of the photo, in whole tiles of an 8 × 8 grid, is held out.
- **Fit.** The tone curve starts from 32-knot quantile matching of the scene's and the JPEG's brightest channel; then table and curve are refined in turn through the profile's own operators. The table is a weighted least squares solve: each pixel asks the eight nodes around it, by the table's own interpolation, for the hue, saturation and value change still missing, weighted by how much that change shows (by saturation and lightness for hue and saturation, by lightness for value). Neighbouring nodes are tied by a smoothness term over the cylinder of hue, saturation and value, the more firmly along hue the nearer grey: a color the photo has little of (a face among trees) is still learned and the nodes around it follow, while the nodes near grey, learned from the few pixels of soft edges, can't zigzag into bands around such an edge. The neutral column is unchanged, and the saturation and value of the least saturated nodes are tied to it as they are to each other, no more firmly: with their value held at grey's, pale colors came out lighter than the camera made them, and the soft edge between two colored lights, which passes through pale colors, showed a ring. Hue shifts stay within ±30° and saturation and value scales within e^±0.7, and neighbouring nodes within fixed slopes, a bound on contradictory pixels (skin in two lights), which would bend a gradient into contours. The value of the least saturated nodes stays within e^±0.12 of grey's: saturation is the least steady thing about a dark or pale color, and a value scale that leaves grey steeply turns noise and soft edges there into contours. The curve's 32 equal-weight bins are also at most 0.06 wide in encoded value, so that a few dark pixels still set the blacks. The base's grey is tinted within 5% to match the camera's grey, which a table can't move. A camera without a matrix first gets its forward matrix from the camera input stage (white-balanced camera RGB before highlight reconstruction, the profile and baseline exposure): constrained ridge least squares that asks each color only for its direction, with camera neutral going to D50 white; coefficients beyond 8 or a condition number of 10⁶ refuse it.
- **Acceptance.** The full render with the look is scored on the held-out tiles against the render it replaces (Standard, or no profile). A color look needs a squared error below 0.7 of the baseline's, an RMS of at most 0.1, no cell of a 3 × 3 grid more than 2 ΔE00 worse, at least 256 held-out pairs and 1% of them in color (in a portrait against grey walls the face is most of the color there is); a curve alone (or a black and white look) a luminance error below 0.7 of the baseline's and a luminance rank correlation of 0.5. Else the photo is refused with the reason. The look that is used is then fitted again to every usable pair, the held-out third included: a small face may lie whole in a held-out tile.

Opening and decoding a photo never fits or reads a preview for it: the provenance facts the fit needs (`Metadata::matrix_source`, `embedded_profile_status`) are values the decoders already compute, and the preview's EXIF, its color conversion, the small renders and the solvers (a few seconds a photo) run only when a fit is asked for. A fitted default for photos without color data must keep it so: fitted once per file and build, kept in the fit cache, and only for those photos.

Everything is deterministic: the solvers run in a fixed order, the renders per pixel. `--report` also scores the fitted look and an unconstrained reference (the look plus a free correction of its remaining error on a 17³ lattice over the scene color) on the scene stage directly, which measures what the representation loses, and `--drop-matrix` fits a matrix for a camera that has one and compares the two (the no-matrix trial). `--dump <dir>` writes, per accepted fit, what a regression check needs to judge it beside its JPEG, which the held-out score can't (contours, blotches, a small face's hue): 1280-pixel renders of the look and of the baseline through the fit's own recipe, the JPEG lined up on them, the table's input and the table.

## Profiles measured on a ColorChecker

**Profile → ColorChecker…** looks for a ColorChecker Classic (24 patches) in the open RAW and shows, before anything changes, the photo as it is with the patches it measured and the photo with the profile and white balance they give (`rawmakase_decode::color_checker`). **Use** puts both in the edit as one History step. **Save Profile** adds the profile to the profile library.

- **Finding the chart.** The photo is searched at 1600 pixels as the edit crops it, so a tighter crop helps with a small chart. Flat, roughly square areas are collected, 6 × 4 lattices are grown from them with their perspective, and the one whose colors are nearest the chart's is taken: at least 14 patches must be areas of their own, and the mean error after a free 3 × 3 fit at most 7 ΔE00. The chart may lie any way round.
- **Measuring.** Patches are read from the camera input stage, before any profile, 25 samples over the middle of each. White balance makes neutral 8 to neutral 3.5 neutral. The forward matrix is fitted by [Camera Look](#camera-look-fitted)'s solver, which keeps white and asks each color only for its direction, so light that falls off over the chart matters less. Patches the sensor clipped are left out; a chart with those greys clipped, or more than six patches, is refused, as is one whose greys disagree by more than 12 % on the light. The reference is X-Rite's CIELAB data (D50, 2°) for charts made since November 2014.
- **The profile** is RAWmakase Standard with the measured forward matrix in place of the one derived from the ColorMatrix. It keeps the ColorMatrix, so Temp and Tint mean what they do under Standard, and Standard's tone curve. It has no look table.
- **Moving it.** Copy and Sync carry the profile to other photos of the same camera without saving it; another camera's photo keeps its own profile. White balance is a group of its own there. An XMP sidecar names the profile only: reading it elsewhere needs the saved profile. Saved, it is a DCP named after the capture time and six digits of its contents, so two measurements don't share a name. It names the camera, not which of a phone's cameras took the chart.
- **The comparison** leaves out AI Denoise and extension filters.
- **Same light only.** On two photos of one chart from a Nikon Z50 II in different light (about 3700 K and 5550 K), the mean error on the patches went from 9.7 to 3.6 ΔE00 and from 3.9 to 2.1. White balance alone gave 3.9 and 3.3. The matrix measured on one did not help the other.

## Rendering

An enhanced XMP profile is resolved against its matching camera DCP. The profile name remains, for example, **Adobe Color**, but the combined rendering contains that camera's matrices and calibration tables plus the XMP look's table and curve. Camera matching is mandatory.

Creative looks (Lightroom's Artistic, B&W, Modern and Vintage groups) name no base profile. RAWmakase puts them over the camera's Adobe Standard when it is imported, as Lightroom does, else over the DNG's own profile, else over RAWmakase Standard. They import without a DCP.

Supported enhanced-profile features:

- Adobe DNG SDK-format HSV big tables, versions 1/2, decoded from Adobe base85 and zlib, with bounded input/output sizes and validation.
- Linear and sRGB value indexing, interpolated hue/saturation/value corrections.
- Adobe RGB tables, 1D and 3D, in sRGB, Adobe RGB, ProPhoto, Display P3 or Rec. 2020 primaries with linear, sRGB, 1.8, 2.2 or Rec. 2020 encoding, described in [RGB tables](#rgb-tables).
- A profile-specific master tone curve, applied separately from the user's point curve, and Red, Green and Blue curves, described in [Channel curves in looks](#channel-curves-in-looks).
- Profile-internal Highlights, Shadows, Clarity, Contrast and Blacks adjustments, plus monochrome conversion. These use RAWmakase's existing approximate operators without moving the user's sliders.
- Profile-internal Exposure, Whites, Vibrance, Saturation, Texture, color mixer, calibration, parametric curve, split toning and post-crop vignette, described in [Settings inside looks](#settings-inside-looks).
- The six Adobe Raw looks: Color, Portrait, Neutral, Landscape, Vivid and Monochrome (these have no Amount), the creative looks Artistic 01–08, B&W 01, B&W 03 to 12, Modern 01–10, and Vintage 01–10, and camera-matching XMPs that carry their RGB table (over the camera's imported Camera Standard DCP, or the one they name).
- Profile Amount for looks that have one (`crs:SupportsAmount`), described below.
- XMP sidecars/presets and Lightroom catalog `Look` records resolve imported profiles by name, UUID when supplied, and camera model.

The existing bounded DCP implementation continues to support imported camera-matching and third-party film profiles. Adaptive/AI profiles, camera-matching XMPs whose RGB table is not in the file (Fujifilm's film simulations, whose tables Camera Raw keeps elsewhere), looks that need a DNG's own RGB tables (`RequiresRGBTables`), looks with settings RAWmakase doesn't apply inside a profile (B&W 02's white balance, the B&W filters' mix, color grading, Dehaze and the other settings not listed above), and unsupported DCP variants fail explicitly. This is not universal Lightroom profile support or pixel-identical Lightroom development.

## Profile Amount

The **Amount** slider under the profile is Lightroom's Profile Amount, 0–200%. It shows for looks that support it and is hidden for every other profile, where Lightroom shows it dimmed at 100%; choosing a profile sets it back to 100%. It reads and writes `crs:Look`'s `Amount` in XMP sidecars, presets and Lightroom catalogs, travels with the Treatment & Profile group in Copy, Paste, Sync and presets, and is its own History step. Amounts outside 0–200% in imported edits are reported and render at 100%.

The rule was measured with Camera Raw 18.7 on the synthetic chart and seven synthetic looks (`tests/corpus/looks`, written by `scripts/corpus/synthetic-looks.py`), each isolating one part, at 0, 50, 100, 150 and 200%:

| Part | Camera Raw's rule | RAWmakase |
|---|---|---|
| Look table | Hue shifts and saturation/value scales grow in proportion to the Amount, also above 100%, within the amount bounds a version 2 table stores. A version 1 table stays at 100% at any Amount. | Same; the table is scaled when the recipe is resolved, so the CPU and GPU paths read one table. |
| Look curve | Up to 100% a blend of no change and the curve; above, the curve is applied a second time at the excess (200% is the curve applied twice). | Same, and the same for the look's channel curves. |
| Internal settings (Shadows, Highlights, Contrast, Blacks, Clarity) | Linear up to 100%; above 100%, every normalized slider `v ∈ [−1, 1]` follows the odds curve `a·v / (1 + (a − 1)·\|v\|)` (+40 Shadows is +57 at 200%, +20 is +33, +60 is +75, matching Camera Raw's rounded direct sliders within 0.004/255 in gamma-1.8 ProPhoto RGB). | Same, added to the user's sliders without moving them. |
| Black & white | A B&W look stays black and white at 0%. | Same. |

The look goes in the same place as at 100%: the table after the camera profile's tables, the curve after its tone curve, the internal settings with the user's. On the synthetic chart (`synthetic-d65`, default render 0.25 mean ΔE00), the `amount-*` cases sit at mean ΔE00 0.18–0.81 at 50% and 0.15–2.35 at 200%: Contrast with Blacks (`amount-contrast-*`) is 0.30 at 50% and 0.46 at 200%, the combined table + curve + Shadows/Clarity look (`amount-look-*`) is 0.57 at 100%, 0.80 at 150% and 0.96 at 200%, and `amount-tones-200` (Shadows +40, Highlights −40 on flat patches) is 2.35.

## RGB tables

Lightroom's Artistic, Vintage and most Modern looks, and Adobe's camera-matching XMPs for Nikon, Panasonic, Sigma and others, carry an RGB table (`crs:RGBTable`, a `Table_<md5>` attribute in the DNG SDK's big-table encoding) beside or instead of an HSV look table. A table is a curve per channel (1D) or a grid over all three (3D, up to 64 divisions per side: Camera Raw 18.7 renders a table of 65, 66 or 96 divisions as if the look had none), stored as 16-bit differences from the identity, with the primaries and encoding it works in, whether colors outside it are clipped or extended, and the amounts it may be applied at. RAWmakase interpolates 3D tables tetrahedrally, as the DNG SDK does, on the CPU and in the GPU shader, which agree within 0.0007 of the output range.

Measured with Camera Raw 18.7 on the synthetic chart and synthetic RGB-table looks (`tests/corpus/looks/synthetic-rgb*.xmp`, from formulas in `scripts/corpus/synthetic-looks.py`):

| Question | Camera Raw's answer | Cases |
|---|---|---|
| Where it applies | After the user's tone controls, point curves, HSL and Saturation, before color grading: `rgb-table-point-curve` is 0.87 ΔE00 from Camera Raw with the table there and 2.80 with it at the end of the profile; with Saturation +50 1.78 against 3.75. | `rgb-table-*` |
| Amount | `r + amount·(table(r) − r)` in the table's encoding, at the look's `RGBTableAmount` (1 when absent) times the Profile Amount, clamped to the bounds the table stores. A 0.5 look at 200% renders as the full table at 100%, identical to the 16-bit level; bounds 0.5–1.5 hold 0% at half and 200% at 1.5. Over 100% the blend can leave 0–1; a table that clips its gamut clips the blend there too, per channel (a dark gray the table turns teal loses its red and green at 200%, rather than its hue). At an amount of 0 RAWmakase leaves the table out, so it clips nothing either. | `rgb-table-50/100/200`, `rgb-half-*`, `rgb-bounds-*`, `cube-creative-33-200` |
| Primaries and encoding | Codes 0–4 are sRGB, Adobe RGB, ProPhoto, Display P3 (D65 white) and Rec. 2020; gamma codes 0–4 linear, sRGB, 1.8, 2.2 and Rec. 2020's curve (BT.2020's, as BT.709's: 4.5·v below 0.018, 1.0993·v^0.45 − 0.0993 above). Code 4 was identified on a 1D table halving each channel: on the gray ramp it matches Camera Raw to 0.02 8-bit levels on average (0.05 at most), where the sRGB curve or a 2.2 or 2.4 power leaves 6–11 on average and up to 12–19. Halving fixes where the curve turns linear (between 0.016 and 0.027 linear), not the 4.5 slope below it, which follows from the curve being continuous. Code 4 renders the same with sRGB or Rec. 2020 primaries. | `rgb-srgb-100`, `rgb-linear-100`, `rgb-p3-100`, `rgb-rec2020-100`, `rgb-rec2020-half-100`, `rgb-code4-half-*` |
| 1D tables | A curve per channel, stored like the 3D samples. | `rgb-1d-100` |
| The extra word some camera-matching tables end with | No visible effect at 0 or 1. | `rgb-flag-100` |

The table-only cases sit at mean ΔE00 0.68–0.81 from Camera Raw (RAWmakase's default render is 0.91), and the look combining an HSV table, a curve and an RGB table at 1.0–1.14. Gamut extension (used by Modern 02 only) adds back what clipping into the table's space removed, in its encoding; it was not checked closely, because RAWmakase compressed out-of-gamut colors toward gray where Camera Raw clips them; RAWmakase now clips per channel too ([out-of-gamut colors](color-pipeline.md#out-of-gamut-colors)).

A look's HSV table and curve stay where they were, with the camera profile; only the RGB table goes late. Recipes with an RGB-table look save as version 9, which earlier releases refuse as newer instead of dropping the table; the table is stored in Adobe's encoding, about 180 KB for a 32-division table.

## .cube LUTs

Camera Raw and Lightroom have no LUT stage: Photoshop's Camera Raw **Create Profile** turns a `.cube` into a creative look profile whose RGB table is the cube, and the third-party LUT packs that ship Lightroom profiles beside their cubes store each cube node for node as such a table. RAWmakase does the same. Importing a `.cube` (from the Profile menu, Preferences or `rawmakase import-profiles`, files or folders) writes a look XMP into the profile library; the cube itself is not kept. From then on it is an ordinary look: it is listed in **Profile**, renders through the [RGB table](#rgb-tables) path on the CPU and GPU, takes a Profile Amount of 0–200%, and is embedded in the recipe with its table, so presets, snapshots and History carry it and deleting the library file later does not change an edit. There is no Recipe field or format change for it.

- **Where it applies.** Where Camera Raw applies RGB tables: after the tone controls, point curves, HSL and Saturation, before Color Grading, which therefore applies on top of the LUT. Like other creative looks it names no base profile and goes over the photo's own: Adobe Standard when imported, else a DNG's own profile, else RAWmakase Standard. A LUT made for a log or HDR input is not a look and renders wrongly here, as in Lightroom.
- **Switching it off and strength.** Choose another profile, or set Amount to 0%, which leaves the table out entirely. Amount blends in the table's encoding as for any RGB table, up to 200%.
- **Conversion.** The table is in sRGB primaries and sRGB encoding, colors outside sRGB clipped before the lookup, amount bounds 0–2: what Camera Raw's Create Profile gives a cube by default ([below](#camera-raws-create-profile)). A 3D cube of 2–64 divisions keeps its grid, node for node, where Create Profile samples it onto 32: resampling onto another grid is lossy. A larger cube (65 is common, and Create Profile refuses it) is sampled onto 64 divisions, the most a table holds, by tetrahedral lookup in the cube, as Create Profile resamples; on `creative-65` from `scripts/corpus/synthetic-cubes.py` that is at most 4.9 8-bit levels off (mean 0.12), where every other node (33) would be 10.6 (0.26) and 32 divisions 9.3 (0.35). A cube with a 1D shaper in front of its 3D table is sampled the same way, shaper first, onto 64 divisions. A 1D cube becomes a 1D table, resampled to 4096 entries above that. Outputs outside 0–1 are clamped, as the table holds no more.
- **Color space.** A LUT expects colors in one color space, and a `.cube` does not say which: most are made for sRGB. As Create Profile asks for it, the import can be told the space for a batch: sRGB, Adobe RGB (1998), Display P3, ProPhoto RGB or Rec. 2020, in the **Import LUTs** window, which opens at sRGB every time so a choice for one pack never applies to the next, or with `--lut-space` on the CLI. **Import profiles…** and the Setup Assistant import cubes at sRGB. The cube's values become the table's samples unchanged, read as values in that space; only the table's primaries and encoding change (Adobe RGB 2.2, Display P3 sRGB's curve, ProPhoto 1.8, Rec. 2020 its own curve), as Create Profile writes them. Colors outside the chosen space are clipped per channel before the lookup, so with the wider spaces fewer colors clip; the table's output goes back from the space's primaries to the color stage, where out-of-sRGB colors are handled as any others ([out-of-gamut colors](color-pipeline.md#out-of-gamut-colors)). Amount blends in the space's encoding. The wrong space cannot be detected, so keep sRGB unless the LUT's maker says otherwise. The space is part of the table's bytes, so of the look's UUID: the same cube imported again in the same space is already imported, and in another space is another look, named by the rule under *Names and groups* (**Portra (Cool)** beside **Portra**), with the first kept, as edits and presets name it. An sRGB import is the same look, byte for byte, as before the space could be chosen.
- **Fidelity report.** Each file is measured at import against its cube, in table space, on its nodes and cell centres and the table's, so the report is the same in every color space: *exact* (within 16-bit rounding), *approximated* with its largest and its mean sampled error in 8-bit levels and why (resampled, shaper baked in, outputs clamped), or *refused* with the reason. A baked shaper is always reported as approximated; its breakpoints are also probed along the gray axis. The sampled maximum is not a mathematical error bound. The status line counts approximated and renamed files and names a LUT import's space when it is not sRGB ("Imported 12 LUTs in ProPhoto RGB · 2 approximated · 1 renamed"), and its tooltip lists them; the CLI prints every file, naming the space when it is not sRGB (`imported as look "Portra" in Adobe RGB (1998): exact`).
- **Refused.** Cubes whose `DOMAIN_MIN`/`DOMAIN_MAX` (or input range) is not 0–1, which Create Profile refuses too, cubes whose shaper reads another range than 0–1 (`LUT_1D_INPUT_RANGE`, as cubes for log or scene-linear input have), `LUT_3D_OUTPUT_RANGE`, and files that are not cubes (such as the macOS `._` files zips carry beside them, which folder imports skip). Other LUT formats (`.3dl`, `.csp`) and zips are not read.
- **HaldCLUTs.** A HaldCLUT `.png`, the format of RawTherapee's Film Simulation packs, is a 3D table stored as an image, and imports exactly as a `.cube` of the same table does: the same conversion, fidelity report, color space choice, names and groups, and the same look when the table is the same. A level-`n` HaldCLUT is `n³` pixels on a side and holds `n²` divisions; its pixels, row by row, are the nodes with red changing fastest, as in a `.cube`. Levels 2–16 are read (8 is 512 pixels and 64 divisions, kept node for node; 12 is 1728 pixels and 144 divisions, and 16 is 4096 pixels and 256 divisions, both sampled onto 64), at 8 or 16 bits, RGB, grayscale (as the black-and-white films are, a gray output), with alpha (ignored) or a palette. The values are read as encoded in the chosen color space, sRGB by default, as RawTherapee applies them; RawTherapee also notes a working profile's name at the end of a file name (`Film_ProPhoto.png`) but does not convert by it, so neither does RAWmakase. A HaldCLUT has no title, so its look has no description. LUT packs ship sample images beside their LUTs, some of a HaldCLUT's size, so a folder's PNGs are imported only when they look like a table: along every line of nodes, each channel's total variation must be at most 3 times its net change (1 for the identity; the 269 HaldCLUTs of RawTherapee's film pack measure 1.0–1.98, photos scaled to 512 and 1728 pixels 5.7 and more). Other PNGs in a folder, and ones too large or unreadable to be a HaldCLUT, are passed over without a report, but one of a HaldCLUT's size that does not decode is reported; a PNG chosen by name is imported whatever it holds, or refused when it is not a HaldCLUT's size. A LUT whose every line rises and falls back to where it started, such as a solarisation, does not pass the check, so import it by name; an image that only brightens from top to bottom, such as a vertical gradient, does pass it. RawTherapee's level-12 film pack imports at about 1 second a file on an Apple M-series Mac, and its level-16 file in about 4, most of it the fidelity check, and its 64-division tables are off by 0.2–0.6 8-bit levels on average and by 1–43 at most, the most at clipped, saturated colors that the films' tables bend sharply at.
- **Names and groups.** The look is named after the file (`Portra.cube` lists as **Portra**); the cube's `TITLE` becomes its description, as packs often repeat one title across files, and its folder its group. LUT packs often keep each format in a folder of its own ("Cube Files", "LUTs", "For Other Programs"), so the group is the nearest folder, up to four up, whose name says more than that: `Moody Pack/For Other Programs/Cube Files/Dusk.cube` is grouped under **Moody Pack**. The search stops at a standard folder such as Downloads or Desktop and at the user's home folder, so a group never names the user: a cube in only such folders takes its own folder's name, and one right in the home folder has no group. A disk's name can be the group, as packs often ship as disk images named after them. Only the path decides, so the same file always gets the same group. Profile names identify looks in the profile list, in recipes and in XMP sidecars, so a name a different profile already has — another folder's Portra, one of the library's DCPs or looks (an Adobe one included), RAWmakase Standard or Color, or Adobe Standard or Color, which Lightroom edits fall back from by name — is never shadowed: the cube is named **Portra (Cool)** after its group, then **Portra (Cool 2)**, and the import reports the rename. The table's MD5 names the table and the look's UUID, so importing the same cube again is recognised by its table under its name or any name it was renamed to (at import, or in [Manage Profiles](#manage-the-library)), whatever folder or group it comes from or how its text is written, and reported as already imported.
- **Profile menu.** Looks are listed by their group (`crs:Group`), one submenu per group, as in Lightroom's profile browser: imported LUTs under their folder's group, and other looks, such as Adobe's Artistic or Vintage ones, under theirs. Camera profiles, RAWmakase Standard and Color, looks without a group and Adobe's looks in Lightroom's "Profiles" group (Adobe Color, Vivid and the other Adobe Raw and Camera Matching looks) stay at the top level, by name. The group belongs to the library's file, not the profile embedded in an edit, so recipes are unchanged; a look whose library file is gone keeps rendering, but no longer appears in the menu. [Manage Profiles](#manage-the-library) renames and moves looks between groups, hides groups and lists favorites first.
- **Looks tab.** Develop's **Looks** tab, beside Presets and History, shows every profile and look the Profile menu offers as a tile of the open photo rendered with it, in the menu's groups and order: Favorites, the top-level profiles, then each group shown. Resting on a tile previews it on the photo; a click chooses it as the menu does (100%, one History step, the Treatment following), and its star makes it a favorite. A search finds a look by title or group. The button beside the Profile drop-down opens the tab on the photo's look. Tiles render as the Presets tab's do, only while nothing else is being edited; a black & white look's tile skips the gray mix a first conversion measures, so it can differ slightly from the photo once clicked ([plan](looks-browser-plan.md)).
- **Lightroom.** The generated XMP is a standard look profile: installed in Lightroom or Camera Raw it renders there, and sidecars that name it resolve back in RAWmakase by name and UUID. The other way does not work: a profile Lightroom creates from the same cube has a UUID of Adobe's own and does not resolve to RAWmakase's import.

### Film looks

Apart from the measured [Fuji-ish looks](#fuji-ish-film-looks), RAWmakase ships no film looks: modelled from datasheets alone, without film shot and scanned to check them, their tones were not right ([#404](https://github.com/pch/rawmakase/pull/404), closed). For a spectral film simulation, bake a cube with [spektrafilm](https://github.com/andreavolpato/spektrafilm) (GPL-3.0, its LUTs CC BY-SA 4.0; run separately, nothing of it is in RAWmakase) and import it like any other. The cube must take sRGB and give sRGB, and its exposure should leave the input's linear values as they are, so that mid gray stays mid gray: `stops_above_midgray = 2.47`, which puts sRGB's 1.0 at 0.18 × 2^2.47. Its default for sRGB is 4 stops, which renders sRGB 0.5 at about 0.76. The `--stops-above-gray` flag of spektrafilm 0.3.4 is ignored, so set it in a spec file:

```toml
# portra400.toml
film_profile = "kodak_portra_400"
print_profiles = ["kodak_portra_endura"]
input_color_space = "sRGB"
output_color_space = "sRGB"
stops_above_midgray = 2.47
```

```bash
spektrafilm-lut build --from portra400.toml --name "Portra 400 Endura" --out ./film-luts
rawmakase import-profiles ./film-luts
```

The look is named after the cube's file (`lut_v034_portra400_portraendura`, so rename the `.cube` first for a shorter name) and grouped under the bundle's folder, **Portra 400 Endura**. Checked with spektrafilm 0.3.4 and Kodak Portra 400 on Portra Endura: the 33³ cube imports exact, and mid gray maps to itself within 0.01. The cube is the film printed on paper (`spektrafilm-lut list film` and `list print` name the stocks), and it applies where every look does, after the tone controls, so the print's own contrast adds to the photo's: in dark or contrasty photos the shadows block up. Lower Contrast or the Profile Amount under it, as with any strong look. Grain, halation and the film's exposure latitude are not in a cube.

### Camera Raw's Create Profile

Measured with Camera Raw 18.7's **Create Profile** (Option-click Create Preset) in Photoshop on the synthetic cubes of `scripts/corpus/synthetic-cubes.py`, its profiles read back with `RgbTable::decode` (the space row from the table's bytes, as the decoder refuses primaries 3 and 4). Errors are against the cube's own tetrahedral lookup, in 8-bit levels, over 400,000 random inputs.

| | Create Profile | RAWmakase |
|---|---|---|
| Table size | The cube's, up to 32: its **Samples** field takes 2–32 and starts at the cube's size or 32. A 1D cube keeps its entries (1024 here). | The cube's, up to 64. |
| 33³ (`creative-33`) | 32 divisions: up to 9.4 off, mean 0.43. | 33: exact. |
| 64³ | 32 divisions: up to 9.1, mean 0.37. | 64: exact. |
| 65³ (`creative-65`) | Refused: "Unable to load the color lookup table. There was an error parsing the file." | 64 divisions: up to 4.9, mean 0.12. |
| Resampling | Tetrahedral lookup in the cube at the new grid's nodes (within 0.007 levels of it). | The same. |
| 1D shaper (`shaper-33`) | Accepted, but the shaper is not applied: up to 255 off, mean 62. | Baked in, 64 divisions: up to 4.7, mean 0.12. |
| `DOMAIN_MIN`/`MAX` | 0–1 accepted; −0.1–1.2 (`domain-33`) refused, as the 65³ cube. | The same. |
| Space | sRGB by default; Adobe RGB, Display P3, ProPhoto RGB or Rec. 2020 on request, written as primaries 1, 3, 2, 4 with encodings 2.2, sRGB, 1.8 and code 4 (sRGB is primaries 0, encoding sRGB). The samples are the same in every space, to 16 bits (`creative-32` in all five): the space changes only the codes after them. | The same five, with the same codes and the same samples. Display P3 and Rec. 2020 profiles made in Camera Raw import as any other. |
| Gamut, amounts | Clip; Min 0%, Amount 100%, Max 200% (bounds 0–2), in every space. For ProPhoto RGB the Gamut menu is disabled, and the table still says Clip. | The same. |
| Flags | `SupportsMonochrome` and `SupportsOutputReferred` true, so Lightroom offers the look for B&W and for JPEG and TIFF photos. | The same. |

### Parity with Camera Raw

Camera Raw photo sidecars store a look's Amount and UUID as child elements. Both
these and the attribute form are read, so 50% and 200% survive XMP import and a
UUID mismatch cannot silently select a same-named look.

The chart cases `cube-*` render the synthetic cubes' looks, as RAWmakase imports them, on the synthetic chart, each look embedded in Camera Raw's sidecar as `synthetic-looks.py`'s are (`tests/corpus/camera-raw/synthetic-d65.json`, checked by `camera_raw_parity_does_not_regress`). Every one sits at mean ΔE00 0.21–0.35 from Camera Raw 18.7, the chart's default render being 0.28: identity, channel swap, hue rotation, posterize, black and white, clamped outputs, a 1D cube, 32, 33 and 65 divisions, Amount 0, 50, 100 and 200%, and Color Grading on top (0.30–0.33). A point curve under the look is 0.47, and Saturation +50 1.28, Saturation's own difference (the same table without a cube, `rgb-table-saturation+50`, is 1.27).

Imported for Adobe RGB and ProPhoto RGB (`cube-*-adobe-rgb-*`, `cube-*-prophoto-rgb-*`): an identity cube in ProPhoto renders as no look (0.28; `cube-identity-33-100` is 0.27), hue rotation in Adobe RGB is 0.28 (0.27 in sRGB), and the creative cube in Adobe RGB 0.37, in ProPhoto 0.41 and at 200% in ProPhoto 0.50 (0.31 and 0.33 in sRGB). On the patches that stay inside sRGB the creative cube is as close as in sRGB (0.25 in Adobe RGB, 0.20 in ProPhoto, 0.25 in sRGB): the difference is in the saturated patches the wider space sends to the edge of sRGB (one channel at 0 or full), where every cube case has its largest errors (hue 315, 300 and 135 at the highest chroma), and of which it has more (237 of 344 in ProPhoto, 145 in sRGB). Imported for Display P3 and Rec. 2020 (`cube-*-display-p3-*`, `cube-*-rec2020-*`): identity cubes render as no look (0.28), and the creative cube is 0.31 in Display P3, 0.34 in Rec. 2020 and 0.40 at 200% in Rec. 2020. Of the table codes, ProPhoto's 1.8 encoding is measured here first; the others are measured on the RGB-table cases above.

A look's own `ConvertToGrayscale` sets the Treatment. Lightroom stores a look in a sidecar or catalog with its settings (`Parameters`), and with the look in them Camera Raw 18.7 ignores the photo's own `ConvertToGrayscale`: a color look over a photo set to black and white renders in color, a black and white look over a photo set to color renders in black and white over the look's table, and settings without the flag render in color. `SupportsMonochrome` and the Amount (0% included) change nothing. RAWmakase reads photo sidecars the same way (#666): `cube-creative-33-bw` (a cube look with `ConvertToGrayscale`) is at 0.29, `look-color-bw` (a non-cube color look with it) at 0.81 and `look-mono-color` (a black and white look over a photo set to color) at 1.19, as close as the look alone. Presets and Lightroom catalog edits that carry a look with its settings are read by the same rule, and so is the Treatment smart collection rule for a photo with only a Lightroom edit; only the sidecar case was measured in Camera Raw. A look whose own profile renders black and white (Adobe Monochrome, B&W 01) still renders black and white in RAWmakase when its settings in the sidecar say color, where Camera Raw renders color; Lightroom doesn't write that combination. A look named without its settings leaves the photo's own flag; Camera Raw renders neither the look nor black and white for one (measured with installed Adobe looks). RAWmakase writes looks with their settings ([Writing looks out](#writing-looks-out)). Choosing Black & White in RAWmakase changes a color profile to Adobe Monochrome, as Lightroom does, when it is imported for the camera ([Treatment](color-mixer.md)); without it the color look stays, and in Camera Raw that is a look whose settings say `ConvertToGrayscale` true, which Camera Raw renders in black and white and then through the look's table, so a color table tints the gray. RAWmakase does the same ([Black & white](color-mixer.md#black--white)): `cube-creative-33-mono` (that look over the chart) is at 0.36 mean ΔE00, against 6.10 when the table ran before the black and white mix and the result was plain gray (#1187).

On 12 CC0 raw.pixls.us photos, four synthetic looks at 100% were also rendered over
Adobe Standard and compared at 1024 px (48 pairs, Camera Raw 18.7). The table reports
the median across photos of each photo's median pixel ΔE00, and its full range.
These are descriptive measurements, not a passed photographic regression gate.

| Synthetic look | Median ΔE00 | Per-photo range |
|---|---:|---:|
| Black and white, 33³ | 0.58 | 0.08–16.11 |
| Creative, 33³ | 1.37 | 0.18–23.84 |
| Creative, 65³ sampled onto 64³ | 1.38 | 0.18–23.85 |
| Hue rotation, 33³ | 1.13 | 0.23–16.33 |

The same photos without a look already differ from Camera Raw by 0.25–17.03
median ΔE00. Subtracting that default distance from the distance with a look is
not an isolated measure of LUT error: a look can amplify or suppress an existing
rendering difference. The photo results therefore do not establish the plan's
no-regression acceptance criterion. The chart covers Amount 0/50/100/200 and the
slider interactions above; the photographic synthetic set covers 100% only.

The photo measurements above are sRGB only; the other spaces are measured on the
chart only. This is a limit on claiming complete Camera Raw parity.

## Settings inside looks

Vintage 07 and Modern 03 and 04 carry develop settings besides their tables: Exposure, Saturation, color mixer bands, the parametric curve, split toning and a post-crop vignette. RAWmakase renders them with the user's settings without moving the user's sliders. Measured with Camera Raw 18.7 on synthetic looks (`synthetic-color`, `-split`, `-parametric`, `-exposure` and `-vignette`) at 50, 100 and 200%:

| Setting | With the user's | Amount | `look-*` cases, mean ΔE00 (50 / 100 / 200%) |
|---|---|---|---|
| Exposure, Saturation, color mixer, parametric curve | Exposure, Saturation and color mixer add to the user's sliders; the parametric curve runs as a second pass after the user's | Linear up to 100%; above 100%, `a·v / (1 + (a − 1)·\|v\|)` (Exposure normalized by 5 EV, so +0.50 EV at 200% is +0.91 EV) | color 0.56 / 0.81 / 1.02, exposure 0.27 / 0.28 / 0.32, parametric 0.23 / 0.24 / 0.25 |
| Split toning | Second grading pass after the user's at Blending 100 (`look-split-grading-shadows-h30` 1.50) | Saturations scale by the same curve; hues and balance stay fixed | 0.33 / 0.39 / 0.78 |
| Post-crop vignette | Replaces the user's: Camera Raw renders a look vignette with the user's −20 exactly as without it | Amount scales by the same curve; midpoint, feather, roundness, highlights and style stay fixed | 0.36 / 0.53 / 0.72 |

Third-party looks such as Really Nice Images' film profiles ([#949](https://github.com/pch/rawmakase/issues/949)) list every Basic, Calibration, Detail and Effects setting, mostly at their defaults. Measured the same way, with a synthetic look holding one setting against the user's slider on the synthetic chart and a crop of a CC0 photo:

| Setting | With the user's | Amount | Look against the user's slider |
|---|---|---|---|
| Whites, Vibrance, Texture, Calibration's red, green and blue Hue and Saturation, Shadows Tint | Added to the user's sliders | As the tone adjustments (`a·v / (1 + (a − 1)·\|v\|)` above 100%) | 0.00 ΔE00 at 50% and 100%; at 150% and 200% matches Camera Raw's odds curve across all tested sliders (see [parity gaps](records/parity-gaps.md#look-profile-amount--100-odds-scaling-2026-11-26)) |
| Sharpening (Amount, Radius, Detail, Masking) and Grain | Ignored: the render is the same as without them (0.00), with or without the user's own sharpening | — | — |
| `OverrideLookVignette` | Ignored, true or false: the look's vignette still replaces the user's | — | — |

RAWmakase reads the first row and accepts the others without applying them, as Camera Raw does. The point curve's name (`ToneCurveName2012`) is a label; the curve's points render. Other settings, such as Dehaze, are still refused.

Six such looks (RNI All Films 5's demo profiles: color, black and white and infrared, with Whites, Vibrance, sharpening and grain among their settings) were rendered over Adobe Standard on the 12 CC0 photos of [Parity with Camera Raw](#parity-with-camera-raw) at 50, 100 and 200%, against Camera Raw 18.7 at 1024 px: median of per-photo median ΔE00 1.66, 1.54 and 2.04 (216 pairs), where the same photos without a look are at 2.09. Each look's error follows its photo's error without one (a street scene 14–21 with every look, at 16.4 without). The one look with a non-zero new setting, Vibrance −10, is at 1.59 at 100% and 1.81 at 200% with it read, 2.01 and 2.92 without. The looks and references are private.

An earlier approximation scaled all look sliders at half the rate above 100% (1.5× at 200%), which happened to sit near the odds curve for values around ±30–40 (`2·0.33 / 1.33 = 0.50`, 1.5×) but undershot smaller sliders such as Exposure +0.50 (`look-exposure-200`: 1.88 → 0.32 mean ΔE00) and parametric curves (`look-parametric-200`: 0.74 → 0.25) and overshot larger ones (`look-split-200`: 1.11 → 0.78). The multi-value Camera Raw 18.7 sweep ([2026-11-26](records/parity-gaps.md#look-profile-amount--100-odds-scaling-2026-11-26)) superseded the half-rate rule with the exact odds curve across every look slider.

## Channel curves in looks

Some third-party looks, such as RNI's Kodak Portra 160 ([#949](https://github.com/pch/rawmakase/issues/949)), carry Red, Green and Blue point curves (`crs:ToneCurvePV2012Red`, `Green` and `Blue`) besides the master one. A channel the look leaves out is the identity, as is a curve from black to white along the diagonal, and a look whose channel curves are all the identity holds none. Measured with Camera Raw 18.7 on three synthetic looks (`synthetic-channels`, with the S master curve as `-curve`, and a Red curve alone as `-red`) on the synthetic chart and on gray and color ramps in HDR:

- **Each curve applies to its own channel** of sRGB-encoded ProPhoto RGB, as the user's channel curves do, after the look's master curve.
- **After the user's settings.** Unlike the look's master curve, which applies with the profile, the channel curves follow the user's Exposure, Contrast and point curves, the user's channel curves included. With the user's red curve, applying the user's first matches Camera Raw's chart to 0.001 encoded on the gray ramp; the look's first misses by up to 0.05 (`look-channels-user-red`: mean ΔE00 0.30 against 1.26).
- **Profile Amount** scales them as the master curve.
- **In HDR** each follows the HDR rule of a look's curve on its channel ([HDR](hdr.md)): a curve that ends at white holds its channel at 16, one that ends below white goes on along its slope.

RAWmakase renders them so. In SDR the user's and the look's curve of a channel are one table; in HDR the look's apply after the user's curves. Where they fall relative to the color mixer, Point Color, Color Grading and a black and white mix wasn't measured: RAWmakase applies them before those, as it does the user's channel curves. On the chart the `look-channels-*` cases sit at mean ΔE00 0.25–0.38 for the channel curves alone at 50–200% (the default render is 0.25), 0.51 and 0.84 with the master S curve at 100% and 200% (`amount-curve-200`, the curve alone, is 0.78), and 0.30–0.48 with the user's red or S curve, Contrast +50 or Exposure +1 (0.26–0.39 for those settings without the look). In HDR, on the gray ramp at limit 8, the rule renders Camera Raw's channels within a median 0.001 stop below white and 0.007 above (p95 0.026–0.036), and also after the user's red or S curve or Contrast +50 (median 0.0008 and 0.007, at most 0.06).

Schema/pipeline 5 embeds the resolved camera profile, enhanced color table, sampled curve, identity and copyright in the recipe. Reopening does not require the source XMP or DCP to remain available. Old schema 1–4 recipes migrate and render with the current engine. Older RAWmakase versions reject version 5 instead of silently dropping enhanced-profile data.

## Writing looks out

Lightroom presets RAWmakase saves and the settings it writes into exported files name the edit's look as Lightroom Classic writes it, so Lightroom and Camera Raw render it:

- The `crs:Look` carries the look's name, Amount, UUID and its `SupportsAmount`, `SupportsMonochrome` and `SupportsOutputReferred` flags, and the look's own settings in `crs:Parameters`: its version, table ids, sliders and point curve, as the look file has them. Their `ConvertToGrayscale` is the edit's Treatment, which Camera Raw takes from the look ([Parity with Camera Raw](#parity-with-camera-raw)).
- A user look's tables (an imported `.cube`, a third-party look) are written beside the settings as `crs:Table_<md5>`. Adobe's looks (their copyright names Adobe) are written without their tables, which Lightroom and Camera Raw have built in.

What Lightroom Classic 15 does, recorded in a scratch catalog on 2026-11-19:

| Action | Result |
|---|---|
| **V** (Black & White) on a color look (Adobe Color, a creative look, or a `.cube` look that supports monochrome) | The profile changes to Adobe Monochrome; the color look is dropped. RAWmakase does the same when Adobe Monochrome is imported. |
| A preset with a color look applied to a black and white photo | The photo turns to color with the look. |
| Save Metadata to File | The look with its full settings in `Parameters`, a user look's table as `Table_<md5>` beside the settings, none for Adobe's looks. |
| A preset whose `Look` names a look without its settings, as RAWmakase wrote them before | Applied as the named look with empty settings (no table): the look doesn't render. Adobe's own presets mark such a look `crs:Stubbed="true"`. |
| A preset whose look isn't installed in Lightroom | Not listed, with its settings or without. |
| RAWmakase's presets with a `.cube` look, in color and in black and white | Applied with the look's table; the black and white one keeps the look under black and white (`ConvertToGrayscale` true in both places). |

Camera Raw 18.7 rendering what RAWmakase writes for the chart's look cases (`tests/corpus/cases.json`, 130 with the `.cube` looks) is at 0.001–0.012 mean ΔE00 from its render of the case itself, with the `.cube` looks rendered from the written tables (the look not installed). The written settings carry `ProcessVersion` 15.4, the version RAWmakase renders with (#1188). Under the 11.0 they carried before, the same settings were at 0.24–0.66, and up to 2.2 for Profile Amounts above 100% (`amount-curve-200`).

The settings are read from the look file when the library reads it, and a catalog stores them once beside the profiles (`recipe_assets`, kind `look_source`), named from each stored edit under `look_source`, so an edit still writes its look after the file is removed from the library. They are found by the look's UUID and a fingerprint of the look as parsed, so an edit made before a look file changed never gets the changed file's settings. An edit whose look has neither (made before RAWmakase kept them, with the file since removed or changed), fitted camera looks and RAWmakase's own looks (RAWmakase Color), which Lightroom doesn't have, are written by name only, as before. Releases that predate this keep the `look_source` reference as an unknown setting.

## Lightroom comparison — 2026-09-26

Six full-size, 16-bit sRGB TIFF references were exported from Lightroom Classic using a separate comparison catalog and copied X100F RAWs. The XMP look parameters contain the actual selected Adobe profile's table and curve. Exported metadata and catalog records were checked to verify the selected look. No original catalog edits or original RAW changes were made.

Measurements are encoded-sRGB MAE at an 800-pixel long edge, using the existing preview comparison script, with no exposure/color fitting or geometric registration. Active-area/demosaicing differences prevent these from being pixel-aligned sensor comparisons.

| Profile | RAW | Adobe Standard baseline MAE | Imported profile MAE |
|---|---|---:|---:|
| Adobe Color | DSCF7853 | 0.03305 | 0.02643 |
| Adobe Portrait | DSCF7845 | 0.01869 | 0.01819 |
| Adobe Neutral | DSCF7866 | 0.03488 | 0.01667 |
| Adobe Landscape | DSCF7853 | — | 0.02786 |
| Adobe Vivid | DSCF7853 | — | 0.03074 |
| Adobe Monochrome | DSCF7853 | — | 0.03087 |

The baseline renders use the same recipe and camera DCP without the enhanced look layer. Color improves approximately 20%, Neutral 52%, and Portrait 3% on these examples. These results support similar overall looks on the tested X100F images, not exact slider equivalence across cameras. Monochrome mixing, local tones, clarity, saturation, lens corrections and detail processing remain independently implemented. A further RAW was rendered with the imported default Adobe Color as a loading/rendering smoke check.

Private comparison files remain in `target/profile-parity/` and a private local directory. The repository contains no private photos, exported references, or Adobe profile assets. Tests cover import persistence/conflicts, malformed and truncated table payloads, synthetic hue rotation, camera restrictions, default selection, XMP/catalog resolution, embedded-profile round trips, finite output, monochrome neutrality and full-image/region equivalence. The supplied 62 DCPs and all six imported Adobe Raw looks passed private checks.
