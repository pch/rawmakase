# People

Status: in progress (issue #1358). Finding people in photos, as Lightroom Classic's
People view does: faces are found in the background, grouped by person, and named
once; names are keywords. Opt-in per catalog and off by default. Faces other
applications named come in through MWG face regions in files, and named faces go out
as regions of exports.

## Turning it on

Preferences › Catalog › People › **Find people in photos**, kept in the catalog
(`meta` `find_people`), as its faces are. Turned on the first time, it downloads the
face models (about 39 MB, once per computer; progress, Cancel, and Retry after a
failure, offered while finding people is on) into this computer's `models` folder,
beside AI Denoise's. The section says how many photos were scanned, how many faces and
people were found, and offers **Delete All Face Data…**, which asks first (a question
forgotten once the page, the window or the catalog is left) and then deletes every
face, scan, rejection and person of the catalog and turns finding people off; people's
keywords stay, on the photos too. It is not undone, and the Undo steps of people made before it
go with it, in another window too (Undo there says all face data was deleted since,
puts nothing back and lets go of the step), and a scan another window started before it keeps nothing, even once finding people is on again: the faces can be found again by turning finding people back on.

## Naming people after an import

Preferences › Catalog › People › **Offer to name people after an import**, off by
default and kept in the catalog (`meta` `name_people_after_import`), means nothing while
finding people is off. With it on, the photos an Import Photos added are remembered
(`LibraryCore::people_imported`); the scan takes the newest import's photos first, and
once none of them is left to scan (a scan of older photos may go on) and grouping's
answer is written, a strip over the Library's
photos says how many of them have faces, with **Name People…** and **Not Now**. A
photo that can't be read doesn't hold it up, and an import with no faces offers
nothing. Name People… opens the People view showing only the import: the named people
with a face confirmed or suggested in it, and the unnamed groups with a face in it,
whole; a person's page shows only their faces from it. **Show Everyone**, or leaving
the view, shows everyone again. A later import's offer takes an earlier one's place;
turning the setting off ends it. Faces are found once the copy ends, so the copy is no
slower: measured on an M4 Pro (release build) with 100 CR3 files (2.5 GB) from a
folder on the internal disk, the copy took 4.5 to 5.4 s with finding people off or on,
and the offer came about 3 s after it ended.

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

## The scan

`app/library/people/scan.rs`, on a thread of its own with the models loaded once, at
utility quality of service on macOS so the interface and Develop come first. On Apple
Silicon the detector runs on the Neural Engine (CoreML limited to the CPU and the Neural
Engine), falling back to the CPU when it can't load there; the embedder runs on the CPU
everywhere (about half the performance cores of a recent Mac, at most four), where it is
faster (17 ms a photo with the detector alone on the Neural Engine, 29 ms with both
there). The Neural Engine computes in half precision, and its detector's landmarks move
a few faces' alignment: over 90 faces the detected faces were the same, and their
vectors alike to the CPU's at a cosine similarity of 0.9999 or more for 95% of them,
below 0.98 for 2 (the worst 0.89). That is rare and within how much two photos of one
person differ, so faces found either way share one key rather than a library being
scanned again on each kind of Mac it is opened on; a face found near a threshold may
still group differently. It scans each master photo never scanned, or whose file's
checksum has changed since (`face_scans`), a batch of 32 at a time, online photos only:
an offline photo is scanned once it is back, and photos added later are picked up. The
photos to scan are worked out again only when something may have changed them (photos
added or removed, a scan ending, more photos online, checksums read, finding people
turned on, the models installed); an idle frame costs nothing measurable. A file
operation stops a scan, and so does a folder change (Synchronize Folder, Add Photo
Folder, Import from Another Catalog), which writes the catalog on a connection of its
own: what the scan read is not saved, no scan starts until it is over, and grouping's
answer waits to be written until then. Grouping may answer while Synchronize Folder's
review is open: a missing photo's faces grouped or suggested meanwhile don't keep its
move or removal from applying, while a face named, or said not to be someone, meanwhile
does, as any change the user makes to the photo. A scan whose
photos moved since it started is dropped. A photo scanned this session whose file is
then checksummed as changed is scanned again in the same session. A
scan saves nothing once finding people is off, as the catalog says at the time: another
window turning it off or deleting all face data stops this one's scan at its next save,
and this one then shows finding people off. For each photo:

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
   shorter side are kept, overlapping ones removed. Each is mapped back to the image
   by each axis's own scale, and its box cut to the image; one showing less than 25
   pixels of itself inside the image (as the black padding of the second pass can
   give) is left out.
4. Each face is aligned (the similarity transform that best takes its landmarks onto
   ArcFace's template) and SFace's vector made a unit one.

Each batch is saved in one transaction with the size of the image read (so the Loupe
places faces only where it shows that frame), and a scan of a file already recorded as
it is changes nothing. A rescan keeps names and rejections on the faces found where they
were. A batch that can't be saved is said once, and its photos wait for the next check
of which photos are online rather than be scanned again at once. A photo whose preview
can't be decoded, or that the models fail on (a runtime error, a panic, the embedder
answering a face with a vector that isn't finite), is skipped
until the next check of which photos are online or a later session, never recorded;
models failing on three photos in a row, or breaking their contract,
stop the scan, and Preferences says why with **Try Again**. The top bar shows **Finding
people · 120 of 4,800** with Stop, which stops scanning until the catalog opens again or
finding people is turned on again; a scan waits to start while heavier work reads files.
The scan, grouping and the People view's face cut-outs are one row of the app's work
table (`work::Kind::FindPeople`): closing doesn't wait for them, and they stop at exit
([Shutdown](shutdown.md)).

The previews are read and decoded on a background thread of their own, at most three
photos ahead of the models (two waiting, one being read), so reading the next photos
overlaps finding the faces in this one.

Measured on an M4 Pro (release build, ONNX Runtime 1.23.2): detecting takes 13 to 19
ms per photo on four CPU threads (both passes), and aligning and embedding 5.5 ms per
face.

## The magnifier's Track Eyes

The magnifier's menu offers **Stay in Place, Track Eyes** while the catalog finds
people (greyed out, "Needs People", otherwise). The parked loupe then shows an eye of a
face found in the photo, so that flipping through photos shows at once whether the
subject's eyes are sharp. Of each face it shows the eye nearer the camera: the one
further from the nose tip, as a face turned away foreshortens its far eye towards it.
It shows the main subject's first, the largest face, a face in a corner counting for
half its area (`rawmakase_faces::eyes`); with more than one face, the arrows of the tab
on its rim step through them left to right, and the face chosen is kept for its photo.
Faces are placed through the edit wherever the photo is shown edited, as the face
boxes are in Develop and the Loupe: an eye is where the edit's crop, straightening,
turn, Upright, Transform and lens corrections put it. Develop places them through the
photo it has open. The grid, Survey, the filmstrip and Compare show a stored render of
the edit instead (`app/library/people/placing.rs`): the photo's metadata is read from
its file's header, and its edit resolved as that render's was (its saved edit, else
its Lightroom edit, else the raw defaults), on a thread of its own, once per render,
which its preview identity names; the loupe waits meanwhile, as while a photo loads.
A render of an edit since changed is never worked out from the new one. Nothing is
stored: the catalog, the photo's file and its sidecar are as they were. A RAW's camera
preview standing in for a render is turned and cropped as the edit is, and so are its
faces. Where it has no eye to show, the tab says why and the loupe tracks the pointer:
an edit whose Upright or Straighten Auto is still to be measured on the photo's pixels
(copied from another photo, or synced) shows its eyes in Develop, which measures it,
and an offline photo with an edit, which the Loupe shows from its stored preview, once
its file is back.

With the pointer on another photo in the filmstrip beside Develop or the Loupe, the
parked loupe shows that photo's eye instead, so sweeping the strip checks each photo's
eyes without opening it. It shows what the strip's photo holds (a stored 1:1 preview,
the camera's preview of a RAW, or the file), and faces are placed on it through the
edit, as above. In the grid and
Survey the loupe parks over the photos, and shows the eye of the photo the pointer is
on, or of the active one, so sweeping or arrowing through a page of photos checks each
one's eyes the same way.

While Adapt to Zoom Changes is on, the loupe on a face shows the level fitted to it
rather than to the view's zoom: the highest of the magnifier's levels (0.125× to 8×)
at which its glass shows half the face's width, measured across the face's box as the
view shows it. Centred on one eye, the eye then shows large while the glass still
reaches past the brow to about the bridge of the nose, and doesn't miss the eye when
the landmarks are a little off. A portrait from a medium-format camera, whose face can
be thousands of pixels across, shows at 0.25× or 0.125×; a face in a group photo,
larger. A level chosen with the wheel or the menu shows instead, until the
view's zoom changes.

## Grouping

`rawmakase_faces::grouping` is pure and deterministic; its thresholds are the
embedder's, in its manifest (`GroupingParams`, one place to tune), and are cosine
distances (1 − cosine similarity). It runs on a thread of its own
(`app/library/people/worker.rs`), which reads every face on a read-only connection of
its own at the start. Once its Library is let go of, or every face is asked for
again, what it works on stops part way, a load of every face as well as a change and the
grouping after it; a grouper stopped so is dropped, and nothing is answered until the
newest load is. It stops when finding people is turned off or all face data is deleted, as its answers
aren't read while off, and starts anew once finding people is on again. It reads every
face again after Set Copy as Master; after the catalog is read again with other numbers
of faces or people than grouping was last told of (photos removed); and after a Keyword
List edit or files' metadata read again that leaves other people than before, as a
person whose keyword is deleted or put back names their faces no more, or again. A
keyword made, renamed (a person's too) or deleted that names no one, a virtual copy or
photos added change no face, and leave grouping as it is. It then takes
only what changed: a scan's batch, and the faces and rejections a person's naming,
rejecting, merging, removing or Undo touched (when those faces can't be read back, it
reads every face again). Its answer is written to the catalog for the faces
it holds, never others, and the catalog never lets it override a name or a rejection.
Until a read of every face succeeds it answers changes with an error, never with a
grouping of only the faces they named; a read that failed (the catalog busy), or an
answer that couldn't be written, has every face read again three times before it is
said, then again after 30 s, twice as long each time, five times at most. An answer is
written only while finding people is on, as the catalog says then: one found off
(turned off in another window) is dropped, and grouping stops as when it is turned off
here. A lost grouping thread is started again, three
times at most.

- **Groups of unnamed faces** are density clusters over each face's 16 nearest
  neighbours within reach. Two faces at most 0.5 apart are neighbours; a face with at
  least three neighbours, itself included, is a core; a core and the cores among its
  nearest are one group; any other face joins its nearest core's group, else none.
  SFace's own threshold for one person is a similarity of 0.363; linking is stricter
  because a chain of looser links joins strangers.
- **Suggestions** are never names: a face is suggested for a person when its two
  nearest of their exemplars (one when they have one face) are each within 0.6, and
  their mean distance is smaller by 0.05 than the next person's. A face rejected for a
  person is never suggested for them and doesn't stand in another's way. Nor is a face
  nearer one of the faces rejected for them than to any of their exemplars (of those,
  256 at most, chosen as exemplars are): the frames of a burst are faces of their own,
  and in an event catalog over half of 1,229 rejections were of a face nearly the same
  as another rejected for that person. Counting rejections so would have caught 91% of
  them there, and rules out 1.1% of the faces confirmed as the person. A rejection
  works out every face against that person again: 46 ms on grouping's thread for
  18,000 faces of 30 people on an M4 Pro, rather than 24 ms.
- **Exemplars** are the confirmed faces a person is compared by: all of them up to
  256 (`EXEMPLARS`), else 256 chosen to cover how they look, so that someone with
  thousands of photos is still recognised at another age, with glasses or in other
  light. The largest face first, then each time the face farthest from those chosen,
  its distance weighted by its size (a face twice the grouping minimum and more counts
  whole, a smaller one down to half), so a rare look gets in and a small blurred face
  less readily; no face is chosen twice. They are worked out again only for a person
  whose confirmed faces changed. Before, 64 spread over the ids were taken; measured
  with a person of 5,000 faces among 15,000, naming 196 more of theirs is grouped in
  0.21 s rather than 0.38 s, as the others' are no longer worked out again each time.
- Faces under 64 pixels on their shorter side are kept and shown but neither grouped
  nor suggested, and so is a face whose vector isn't a unit one (not finite, or cut
  short), which the embedder never gives.
- A group keeps its id while most of its faces do; new groups get ids above every id
  given this session and every id the faces were stored with.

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
Auto Settings, Rotate, Edit In, Save Metadata to Files, Create Virtual Copy, Merge to HDR and Panorama and the
Keyword Set keys do nothing there; Undo and Redo work. In the macOS menu bar, Export…,
Edit In, the merges and Auto Stack are off over it, and Select All chooses what the view
shows, as Cmd+A does there. The right panel's controls (the photo's metadata, Quick
Develop, Sync Settings) are drawn off over it too.

- **The overview**: People and its icon, **Search People** (named people whose name
  holds what is typed) and a **…** menu (sort named people by name or by number of
  photos, Show Hidden People, Always Show Faces in the Loupe). Round face tiles, the
  face cut out of its photo's preview with room around it: named people first, by name,
  each with their name and "N Photos"; then the unnamed groups, the biggest first, with
  "N Photos" alone. Two people of one name are two tiles. Faces are cut out only for
  the rows on screen, of photos that are online; those on screen are kept, and a few
  hundred more.
- **Naming a group**: click its tile (or press Enter with its focus, or Name… on a
  right-click) and a name field opens under it at once, focused; type a name and press
  Enter, or pick a person whose name starts as typed (with their photo count, so two of
  one name are told apart); Escape, Enter on no name or a click elsewhere leaves it
  unnamed. A new name makes the person and
  their keyword *People* › name; a name a person has already joins the group to them.
  Dropping a group on a person names it so; dropping a person on another merges the
  first into the second. Shift+click or Cmd+click chooses groups (Cmd+A all of them),
  and **Name…** (Return) names them together. A name or a drop goes to the group's faces
  as they were when the field opened or the drag started: a face grouping adds meanwhile
  stays unnamed. An unnamed group has no page: what a page
  holds (a person's faces, suggestions for them, their photos by their keyword) is a
  person's, and naming the group is one click and a name away.
- **A person's page** (click their tile): their name, edited where it is (click it, or
  Rename… in the **…** menu or on a right-click of their tile: the name is selected in a
  field; Enter renames their keyword, one step for Undo, as the Keyword List does;
  Escape keeps it), the faces suggested for them ("Is this Ann?") with ✓ and ✗ and
  Confirm All, and their confirmed faces, each with ✗ (**Not Ann**) as the suggestions
  have. Faces are chosen as photos are in the grid, within one section (the suggestions
  or the confirmed faces): a click chooses one, Shift+click a range, Cmd+click one more
  or one less, Cmd+A all; **Confirm** (Return, suggestions) and **Not Ann** (Delete) at
  the top then take them all as one step for Undo, and the choice clears. **Show
  Photos** shows All Photographs filtered by their keyword, as the Keyword List's arrow
  does. Hide Person and Remove Person (their faces nobody's, their keyword kept) are in
  the **…** menu.

Saying a face is not someone, from their page or the Loupe, whether it was confirmed
or suggested, makes it nobody's (so it can join a group again), remembers that it is
not them (never suggested for them again, nor are the faces more like it than like
them, as another frame of the same burst), and takes their keyword off its photo only
where naming gave it there and no other face in the photo is theirs; a keyword the
photo had before, or was given by hand, stays.

Naming, confirming, rejecting, merging and removing are each one step for Undo
(`PeopleCommand`): the faces and people the change touched, their rejections and the
person keywords on their photos are put back as they were. Hiding a person isn't
undone. Removing a person leaves their keyword on their photos and those photos'
virtual copies as the user's: naming someone by it there again and unnaming them
leaves it, and so does undoing a Keyword List change to it made before. Deleting a person's keyword in
the Keyword List makes their faces nobody's, to be grouped and named again, until an
Undo of the deletion brings the person back with them.

## Over the Loupe

The faces of the photo shown, as boxes while the pointer is over it (or always, from
the People view's menu), at Fit: each with its person's name, a suggestion's name
with a question mark, or "Who is this?". Clicking the label names the face there; a
confirmed face's name cleared makes it nobody's. A right-click on a named face offers
**Not Ann** and **Name…** (someone else). A RAW the Loupe shows through
Develop's pipeline places the boxes through its edit (crop and transform), as
Develop's tools place theirs: a box is around all four corners of a face the edit
turns, and a face the crop cuts away has no box and no label. Enter names the face,
Escape or a click elsewhere leaves it as it was, and the field goes when the Loupe
shows another photo or closes, or its face is gone (the photo scanned again). Keys
typed right after the click go to the field, not to the photo's shortcuts. Faces are found in the embedded preview, while
Develop's image space is the camera's default crop: where the two have different
shapes (a camera whose preview isn't its default crop), the photo shows no boxes
rather than misplaced ones. The repository has no RAW like that to measure with. A
photo the Loupe shows without Develop's pipeline (an offline photo's stored preview,
or the grid's thumbnail while its own loads) has boxes only while it is unedited: an
edited one is shown as its crop left it.

## Export

Export's metadata has **Remove Person Info** (Lightroom's name for the option; on by
default, and in settings saved before there was a choice, as RAWmakase's choice for
privacy). With it off, and descriptive metadata included, each face a person was named
by goes into the file's XMP as an MWG face region of the exported image (see below),
with its person's name, while the photo has the person's keyword and the keyword is
included on export (a region never names someone the keywords leave out); the regions
are moved by the photo's crop and cut to it, and a face the crop cuts off is left out.
A photo whose Develop frame isn't the shape of the preview its faces were found in
(see Over the Loupe) exports no regions rather than misplaced ones. With it on, the
person keywords (those of people removed, merged into another or deleted with all face
data too, as their keywords stay on the photos) and the regions are both left out, and
file names made with the Keywords token leave those keywords out too. A keyword under a
person's (People > Ann > Birthday) is written alone, without the names down to the
person's, as Lightroom writes a keyword whose parents don't export, so no field names
the person; what Lightroom Classic does with such a keyword is not measured.
Suggested and unnamed faces, and the faces' landmarks and vectors, never go into a
file.

## Face regions from other applications

Faces named elsewhere suggest names; they never name anyone by themselves. Each region
is kept in `faces` with its name alone (`name`, no person), under a model of its own
(`mwg-rs`): never grouped, shown or counted, and nothing anyone sees, no person and no
keyword, is made from it, so reading regions while finding people is off leaves no
trace but those rows. When a scan finds a face where a region is, it suggests the
region's name for it (the Loupe says "Ann?"); naming the face confirms it, as one step
for Undo, and only then is the person made with their keyword. Someone who has that
name already is that person; else the photo's own keyword of that name is theirs where
it may be a person's (under *People*, or at the top of the list, as Lightroom names
people), never one elsewhere ("Places › Jordan"). Where someone has the name already,
the photo's own keyword of that name that may be a person's is made a person's keyword
too when the face is named or confirmed as them, so Remove Person Info leaves it out of
exports as it leaves out theirs; that isn't undone. Naming, unnaming or rejecting a face
settles the suggestion: a rescan keeps the decision rather than suggest the name again,
and a face rejected for someone is never suggested their name (names compare as
keywords do, whatever their case). A suggestion shows only while a region of that name
is on the photo, and a rescan works suggestions out again from the regions there.

A face takes a region's name when their boxes overlap by at least 0.3 (intersection
over union), as other applications draw regions less tightly than the detector does;
regions go to faces by overlap over all pairs of a photo, a name to one face only
(regions of one name, written twice or by a master and its virtual copy, are used up
together), and a region whose name a face found again is confirmed as goes to no
other. Regions are kept in the frame of the image as stored and turned upright by the
orientation the photo's preview was turned upright by when it was decoded (a RAW
preview's own, else the RAW's; another file's EXIF orientation, an orientation only in
XMP, `tiff:Orientation`, not read). A photo turned a quarter (orientations 5 to 8), or
one whose orientation the decoding couldn't say, gets no suggestions until that frame
is measured on real files, as a region read in the wrong frame could suggest a
stranger.

Regions are MWG's (`mwg-rs:Regions`, the Metadata Working Group's guidelines 2.0,
section 5.9, as Lightroom Classic, digiKam, Picasa and phones write them): read with the
rest of a file's XMP, from its sidecar or its own XMP, on Add Photo Folder and Read
Metadata from Files; only named regions of type Face. Read Metadata from Files takes the
file's regions as they are now, none when it has none (a file with no XMP left, its
sidecar deleted say, too; a file it can't open, offline say, keeps them, and a region
it no longer has binds no name); Add Photo Folder reads them only
for a photo with none. Regions read for a photo scanned already suggest names once its
file is scanned again. Undo of Read Metadata from Files puts back what it changed but
not the regions it replaced; reading the files again reads them again. An export writes
regions as MWG has them, in the exported image, which is upright, each covering its
face's whole outline as the export renders it (distortion bows a box's edges). A face
with a point of its outline an Upright correction puts behind the camera gets no region;
one with a corner there gets no box in the Loupe.

## In the catalog

The tables and what Export as Catalog and Import from Another Catalog do with them
are in [catalogs](catalogs.md#people). A name binds only to a person's keyword or a
keyword under the top-level *People*, except that a name a face region suggested, confirmed while no
one has it, may take the photo's own top-level keyword of that name (see Face regions
from other applications); unnaming takes a keyword back only from photos naming gave
it to (`face_keywords`, which a trigger forgets as soon as anything else takes the
keyword off). An Undo after a photo was scanned again leaves that photo's keywords to
the faces found again, and the rejections a rescan carried to them: an Undo puts back
only the rejections its change made or took away.

Naming, unnaming, merging, removing and their Undo change photos' keywords, so with
automatic sidecar writing on they queue the photos' XMP sidecars like any keyword
change ([Writing XMP sidecars](catalogs.md#writing-xmp-sidecars)); regions a sidecar
holds stay as they are. A change that leaves a photo's keywords as they were queues
nothing. Reading the name back from the file leaves the keyword naming's to take back.

## Not yet

- A keyboard shortcut for the People view (Lightroom's O is Develop's crop overlay
  here).
- Tiling large group photos for small faces; grouping from nothing for very large
  libraries in less than linear-in-pairs time.
- The People view cuts its face tiles from the preview as the file has it, so the
  faces of a photo rotated in RAWmakase show there unturned. (The Loupe's boxes turn
  with it: see Over the Loupe.)
- Writing regions into sidecars or the photos' own XMP, and pets' or other regions than
  faces. (A person's keyword goes to the photo's sidecar as any keyword does: see
  In the catalog.)
