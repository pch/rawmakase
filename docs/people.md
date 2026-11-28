# People

Status: in progress (issue #1358). Finding people in photos, as Lightroom Classic's
People view does: faces are found in the background, grouped by person, and named
once; names are keywords. Opt-in per catalog and off by default. Faces other
applications named come in through MWG face regions in files and Lightroom Classic
catalogs, and named faces go out as regions of exports. The user may run model
files of their own in place of the built-in ones.

## Turning it on

Preferences › Catalog › People › **Find people in photos**, kept in the catalog
(`meta` `find_people`), as its faces are. Turned on the first time, it downloads the
face models (about 39 MB, once per computer; progress, Cancel, and Retry after a
failure) into this computer's `models` folder, beside AI Denoise's. The section says
how many photos were scanned, how many faces and people were found, and offers
**Delete All Face Data…**, which asks first and then deletes every face, scan,
rejection and person of the catalog and turns finding people off; people's keywords
stay, on the photos too. It is not undone, and the Undo steps of people made before it
go with it: the faces can be found again by turning finding people back on.

## Models

Two ONNX models from OpenCV Zoo, run through the ONNX Runtime the app bundles
(`crates/rawmakase-faces`):

- **YuNet 2023mar** finds faces, each with a score and five landmarks (the eyes, the
  nose tip and the mouth corners). MIT.
- **SFace 2021dec** turns a face aligned to a 112 × 112 template into 128 numbers, a
  unit vector; two faces of one person are close in angle. Apache-2.0.

Their licences, sources and training data's terms are in
[Native dependencies](dependencies.md). Faces are stored with the pair and its version
(`FaceModels::key`), so another model's faces are never compared with these; a new
version scans again.

### Your own models

Preferences › Catalog › People › **Use Your Own Model Files…** runs a detector and an
embedder the user chooses, in ONNX format, in place of the built-in pair, on this
computer (the choice is the session's, as the models folder is this computer's).
RAWmakase ships no such file and names none: whether a file may be used, and how well
it works, is the user's to judge. The files are chosen in turn, the detector first,
and each is read once for its SHA-256 off the interface's thread. They must keep the
built-in pair's contract (`crates/rawmakase-faces/src/custom.rs`), which loading them
checks:

- **The detector**: one input of `[1, 3, 640, 640]` 32-bit floats, the photo in BGR
  order with values 0 to 255, scaled to fit and padded with black on the right and at
  the bottom. Outputs on three grids of strides 8, 16 and 32, named for the stride, one
  row per cell in row-major order: `cls_<s>` and `obj_<s>` (`[1, cells, 1]`; a face's
  score is the square root of their product), `bbox_<s>` (`[1, cells, 4]`: the box's
  centre as an offset from the cell and the logarithms of its width and height, all in
  strides) and `kps_<s>` (`[1, cells, 10]`: the subject's right eye, left eye, nose tip,
  right and left mouth corners as offsets from the cell, in strides).
- **The embedder**: one input of `[1, 3, 112, 112]` 32-bit floats, a face aligned to
  ArcFace's five-point template, in RGB order with values 0 to 255; one output of
  `[1, n]`, a vector of any length.

Dimensions may be left open in the files; each model is one file with its weights
inside, read once, checked against the digest it was chosen with and loaded from those
bytes. The scan's settings (thresholds, the second
pass, the smallest face) and grouping's thresholds are the built-in pair's, which
another embedder's distances may not suit. Faces are kept under a key made of both
files' digests (`custom-<detector>-<embedder>-v1`), so they are never compared with
another model's: choosing them scans every photo again for them, and choosing the
built-in models again shows the faces those found. People are shared: a person named
with one set of models is that person with the other, and counted with the models in
use. A file changed since it was chosen, or one whose inputs or outputs break the
contract, isn't loaded, and models that break it on a photo (an answer of the wrong
shape) stop the scan, keeping the photos read before and recording nothing for the
others. The section says why, with **Try Again**.

## The scan

`app/library/people/scan.rs`, on a thread of its own with the models loaded once, at
utility quality of service on macOS so the interface and Develop come first. On Apple
Silicon the detector runs on the Neural Engine (CoreML limited to the CPU and the
Neural Engine), falling back to the CPU when it can't load there; the embedder runs on
the CPU everywhere (about half the performance cores of a recent Mac, at most four),
where it is faster (17 ms a photo with the detector alone on the Neural Engine, 29 ms
with both there). The Neural Engine computes in half precision, and its detector's
landmarks move a few faces' alignment: over 90 faces the detected faces were the same,
and their vectors alike to the CPU's at a cosine similarity of 0.9999 or more for 95%
of them, below 0.98 for 2 (the worst 0.89). That is rare and within how much two
photos of one person differ, so faces found either way share one key rather than a
library being scanned again on each kind of Mac it is opened on; a face found near a
threshold may still group differently. It scans each master photo never scanned, or whose file's checksum has
changed since (`face_scans`), a batch of 32 at a time, online photos only: an offline
photo is scanned once it is back, and photos added later are picked up. The photos to
scan are worked out again only when something may have changed them (photos added or
removed, a scan ending, more photos online, checksums read, finding people turned on,
the models installed); an idle frame costs nothing measurable. A file operation stops
a scan, and a scan whose photos moved since it started is dropped. For each photo:

1. Its file is read before and after: one that changed meanwhile, or can't be read,
   keeps nothing and is tried again. So does a file whose preview can't be decoded: a
   read error doesn't make it a photo without faces.
2. The image is the photo's embedded preview as the Library reads it (the smallest
   reaching 1,600 pixels; the decoded file for JPEGs and the like), turned upright by
   its file's orientation; never a demosaic. Faces are kept in that upright frame, as
   fractions of its width and height.
3. YuNet runs twice: on the image fitted to its 640 × 640 input, and fitted to 320
   pixels of it, for faces too large for the first pass (YuNet finds faces of about 10
   to 300 of its pixels). Faces scoring at least 0.8 and at least 25 pixels on their
   shorter side are kept, overlapping ones removed.
4. Each face is aligned (the similarity transform that best takes its landmarks onto
   ArcFace's template) and SFace's vector made a unit one.

Each batch is saved in one transaction with the size of the image read (so the Loupe
places faces only where it shows that frame), and a scan of a file already recorded as
it is changes nothing. A rescan keeps names and rejections on the faces found where they
were. A batch that can't be saved is said once, and its photos wait for the next check
of which photos are online rather than be scanned again at once. A photo whose preview
can't be decoded, or that the models fail on (a runtime error, a panic), is skipped
until the next check of which photos are online or a later session, never recorded;
models failing on three photos in a row, or breaking their contract,
stop the scan, and Preferences says why with **Try Again**, for the built-in models as
for one's own. The top bar shows **Finding people · 120 of 4,800** with Stop, which stops
scanning until the catalog opens again or finding people is turned on again; a scan
waits to start while heavier work reads files. The scan, grouping and the People view's face
cut-outs are one row of the app's work table (`work::Kind::FindPeople`): closing
doesn't wait for them, and they stop at exit ([Shutdown](shutdown.md)).

The previews are read and decoded on a background thread of their own, at most three
photos ahead of the models (two waiting, one being read), so reading the next photos overlaps finding the faces in
this one; a CR3's is its 1620 × 1080 preview, not its full-size JPEG.

Measured on an M4 Pro (release build, ONNX Runtime 1.23.2): detecting takes 13 to 19
ms per photo on four CPU threads (both passes), and aligning and embedding 5.5 ms per
face; reading a CR3's or a DNG's 1620-pixel preview 7 to 16 ms. A scan of 60 CR3 and
DNG photos took 28 ms a photo on the CPU alone (165 ms before the mid-sized CR3
preview was read and the reads overlapped) and 94 ms of CPU time; with the detector on
the Neural Engine, 32 ms (the models' loading, 0.35 s, included) and 60 ms of CPU
time.

## Grouping

`rawmakase_faces::grouping` is pure and deterministic; its thresholds are the
embedder's, in its manifest (`GroupingParams`, one place to tune), and are cosine
distances (1 − cosine similarity). It runs on a thread of its own
(`app/library/people/worker.rs`), which reads every face on a read-only connection of
its own at the start (and after all face data is deleted) and then takes only what
changed: a scan's batch, and the faces and rejections a person's naming, rejecting,
merging, removing or Undo touched. Its answer is written to the catalog for the faces
it holds, never others, and the catalog never lets it override a name or a rejection.
Until a read of every face succeeds it answers changes with an error, never with a
grouping of only the faces they named; a read that failed (the catalog busy) is tried
again three times before it is said, then again after 30 s, twice as long each time,
five times at most. A lost grouping thread is started again, three
times at most.

- **Groups of unnamed faces** are density clusters over each face's 16 nearest
  neighbours within reach. Two faces at most 0.5 apart are neighbours; a face with at
  least three neighbours, itself included, is a core; a core and the cores among its
  nearest are one group; any other face joins its nearest core's group, else none.
  SFace's own threshold for one person is a similarity of 0.363; linking is stricter
  because a chain of looser links joins strangers.
- **Suggestions** are never names: a face is suggested for a person when its two
  nearest confirmed faces of theirs (of at most 64 of them, spread over their ids;
  one when they have one) are each within 0.6, and their mean distance is smaller by
  0.05 than the next person's. A face rejected for a person is never suggested for
  them and doesn't stand in another's way.
- Faces under 64 pixels on their shorter side are kept and shown but neither grouped
  nor suggested.
- A group keeps its id while most of its faces do; new groups get ids above every id
  ever given (`face_group_id` in `catalog_counters`).

What grouping keeps grows with the faces, not with the square of the biggest
person's. Measured on an M4 Pro with a synthetic catalog of 48,000 photos and 60,000
faces of 3,000 people, one of them a fifth of all faces, over several runs: grouped
from nothing in 15 to 27 s on grouping's thread (it grows with the square of the
faces); naming a group of 20 faces takes 8 ms on the interface's thread and is grouped
0.25 s later; naming one of 12,000 takes 0.65 to 0.86 s on the interface's thread and
0.9 to 1.2 s until grouped, 1.55 s with other work running (it reads each face named
one query at a time); an idle frame costs 24 to 41 ns. The thresholds are first
values, to be tuned on real libraries.

## The People view

A Library view beside Grid, Loupe, Compare and Survey (its button in the toolbar
under the photos; no key yet), as Lightroom Classic's People view is one, in place
of the grid and with the panels as they are. No key acts on the photos it hides: the
grid's keys (arrows, Select All, Delete), ratings, flags and labels, and Export, Sync,
Auto Settings, Rotate and the Keyword Set keys do nothing there; Undo and Redo work.

- **The overview**: People and its icon, **Search People** (named people whose name
  holds what is typed) and a **…** menu (sort named people by name or by number of
  photos, Show Hidden People, Always Show Faces in the Loupe). Round face tiles, the
  face cut out of its photo's preview with room around it: named people first, by
  name, each with their name and "N Photos"; then the unnamed groups, the biggest
  first, with "N Photos" alone. Two people of one name are two tiles.
- **Naming a group**: click its tile (or press Enter with its focus, or Name… on a
  right-click) and a name field opens under it at once, focused; type a name and press
  Enter, or pick a person whose name starts as typed (with their photo count, so two
  of one name are told apart); Escape leaves it unnamed. A new name makes the person
  and their keyword *People* › name; a name a person has already joins the group to
  them. Dropping a group on a person names it so; dropping a person on another merges
  the first into the second. An unnamed group has no page: what a page holds (a
  person's faces, suggestions for them, their photos by their keyword) is a person's,
  and naming the group is one click and a name away.
- **A person's page** (click their tile): their name, edited where it is (click it,
  or Rename… in the **…** menu or on a right-click of their tile: the name is selected
  in a field; Enter renames their keyword, one step for Undo, as the Keyword List does;
  Escape keeps it), the faces
  suggested for them ("Is this Ann?") with ✓ and ✗ and Confirm All, and their
  confirmed faces; click faces to choose them, then **Not Ann** rejects them.
  **Show Photos** shows All Photographs filtered by their keyword, as the Keyword
  List's arrow does. Hide Person and Remove Person (their faces nobody's, their
  keyword kept) are in the **…** menu.

Naming, confirming, rejecting, merging and removing are each one step for Undo
(`PeopleCommand`): the faces and people the change touched, their rejections and the
person keywords on their photos are put back as they were. Hiding a person isn't
undone.

## Over the Loupe

The faces of the photo shown, as boxes while the pointer is over it (or always, from
the People view's menu), at Fit: each with its person's name, a suggestion's name
with a question mark, or "Who is this?". Clicking the label names the face there; a
confirmed face's name cleared makes it nobody's. A RAW the Loupe shows through
Develop's pipeline places the boxes through its edit (crop and transform), as
Develop's tools place theirs. Faces are found in the embedded preview, while
Develop's image space is the camera's default crop: where the two have different
shapes (a camera whose preview isn't its default crop), the photo shows no boxes
rather than misplaced ones. The repository has no RAW like that to measure with.

## Export

Export's metadata has **Remove Person Info** (Lightroom's name for the option; on by
default, and in settings saved before there was a choice, as RAWmakase's choice for
privacy). With it off, and descriptive metadata included, each face a person was named
by goes into the file's XMP as an MWG face region of the exported image (see below),
with its person's name, while the photo has the person's keyword and the keyword is
included on export (a region never names someone the keywords leave out); the regions are moved by the photo's crop and cut to it, and a
face the crop cuts off is left out. A photo whose Develop frame isn't the shape of the
preview its faces were found in (see Over the Loupe) exports no regions rather than
misplaced ones. With it on, the person keywords and the regions are both left out.
Suggested and unnamed faces, and the faces' landmarks and vectors, never go into a
file.

## Face regions from other applications

Faces named elsewhere suggest names; they never name anyone by themselves. Each region
is kept in `faces` with its name alone (`name`, no person), under a model of its own
(`mwg-rs` for files, `lightroom` for Lightroom Classic): never grouped, shown or
counted, and nothing anyone sees, no person and no keyword, is made from it, so
reading regions while finding people is off leaves no trace but those rows. When a scan
finds a face where a region is, it suggests the region's name for it (the Loupe says
"Ann?"); naming the face confirms it, as one step for Undo, and only then is the person
made with their keyword. Someone who has that name already is that person; else the
photo's own keyword of that name is theirs where it may be a person's (under *People*,
or at the top of the list, as Lightroom names people), never one elsewhere ("Places ›
Jordan"). Naming, unnaming or rejecting a face settles the suggestion: a rescan keeps
the decision rather than suggest the name again, and a face rejected for someone is
never suggested their name (names compare as keywords do, whatever their case). A
suggestion shows only while a region of that name is on the photo, and a rescan works
suggestions out again from the regions there.

A face takes a region's name when their boxes overlap by at least 0.3 (intersection
over union), as other applications draw regions less tightly than the detector does;
regions go to faces by overlap over all pairs of a photo, a name to one face only
(regions of one name, written twice or by a master and its virtual copy, are used up
together), and a region whose name a face found again is confirmed as goes to no
other.
Regions are kept in the frame of the image as stored and turned upright by the file's
EXIF orientation (an orientation only in XMP, `tiff:Orientation`, is not read); a file
turned a quarter (orientations 5 to 8) gets no suggestions until that frame is measured
on real files, as a region read in the wrong frame could suggest a stranger.

- **MWG regions** (`mwg-rs:Regions`, the Metadata Working Group's guidelines 2.0,
  section 5.9, as Lightroom Classic, digiKam, Picasa and phones write them): read with
  the rest of a file's XMP, from its sidecar or its own XMP, on Add Photo Folder and
  Read Metadata from Files; only named regions of type Face. Read Metadata from Files
  takes the file's regions as they are now, none when it has none; Add Photo Folder
  reads them only for a photo with none. Regions read for a photo scanned already
  suggest names once its file is scanned again. An export writes regions as MWG has
  them, in the exported image, which is upright.
- **Lightroom Classic**: importing a catalog brings each face a person was named by
  (`AgLibraryFace` with an `AgLibraryKeywordFace` the user picked and didn't reject),
  with its keyword's name, on the master of the photo Lightroom has it on. Faces
  Lightroom only suggested, or that were rejected, stay behind, as do its own face
  vectors; the regions in the XMP Lightroom keeps for a photo are not read, as its face
  tables are the source. Lightroom's corners are taken to be of the image as stored, as
  MWG's are, an assumption no catalog here could check.

## In the catalog

The tables and what Export as Catalog and Import from Another Catalog do with them
are in [catalogs](catalogs.md#people). A name binds only to a person's keyword or a
keyword under *People*, except that a name a face region suggested, confirmed while no
one has it, may take the photo's own top-level keyword of that name (see Face regions
from other applications); unnaming takes a keyword back only from photos naming gave
it to (`face_keywords`, which a trigger forgets as soon as anything else takes the
keyword off). An Undo after a photo was scanned again leaves that photo's keywords to
the faces found again.

## Not yet

- A keyboard shortcut for the People view (Lightroom's O is Develop's crop overlay
  here).
- Tiling large group photos for small faces; grouping from nothing for very large
  libraries in less than linear-in-pairs time.
- A photo rotated in RAWmakase after it was scanned shows its boxes in the file's
  orientation.
- Writing regions into sidecars or the photos' own XMP (sidecars are never written),
  and pets' or other regions than faces.
