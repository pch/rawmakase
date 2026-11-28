# People

Status: in progress (issue #1358). Finding people in photos, opt-in and off by default.
What is here: the models and their pack, the pipeline from an image to faces, grouping
faces by person, and the catalog's tables and operations. Not yet: the setting, the
background scan, the People view, face boxes in the Loupe, MWG regions in XMP and
Lightroom's faces.

## Models

Two ONNX models from OpenCV Zoo, run through the ONNX Runtime the app bundles
(`crates/rawmakase-faces`):

- **YuNet 2023mar** finds faces, each with a score and five landmarks (the eyes, the
  nose tip and the mouth corners). MIT.
- **SFace 2021dec** turns a face aligned to a 112 × 112 template into 128 numbers, a
  unit vector; two faces of one person are close in angle. Apache-2.0.

They are downloaded, not bundled: 38.9 MB in one pack (both models and their licence
texts), each file checked by SHA-256, in the `models` folder of this computer's data
folder, beside AI Denoise's. Their licences, sources and training data's terms are in
[Native dependencies](dependencies.md). Faces are stored with the pair and its version
(`FaceModels::key`), so another model's faces are never compared with these; a new
version scans again.

## From an image to faces

The caller passes an 8-bit RGB image, the photo's embedded preview as the Library
reads it (no demosaic), unrotated. `FaceFinder::find`:

1. scales it to fit 640 × 640 (each pixel the mean of the area it covers), pads the
   rest with black and runs YuNet on it in BGR order, 0 to 255, as OpenCV's
   `FaceDetectorYN` does;
2. reads each grid cell's face back (OpenCV's decoding for this model) and keeps faces
   scoring at least 0.8 and at least 25 pixels on their shorter side, overlapping ones
   removed (intersection over union above 0.3), at most 200;
3. aligns each face: the similarity transform that best takes its landmarks onto
   ArcFace's template, then the face warped through it out of the full image, read
   between pixels;
4. runs SFace on it in RGB order, 0 to 255, and makes the vector a unit one.

Boxes and landmarks come back as fractions of the image's width and height. Each
model runs in a few milliseconds, so a run is not watched by a thread that could stop
it part way: a cancel is seen between runs.

Measured on an M4 Pro (release build, ONNX Runtime 1.23.2), per photo: detection
takes 5 to 8 ms on 8 CPU threads, 7 to 9 ms on 4 and 17 to 20 ms on one, whatever the
image's size (the resampling grows with it: 1024 × 512 and 2048 × 1150 were measured);
each face then takes 4 ms to align and embed on 8 threads, 5 ms on 4 and 16 ms on one.
On CoreML, detection takes 3 to 6 ms but each face 12 ms: the embedder runs partly on
the CPU there.

## Grouping

`rawmakase_faces::grouping` is pure and deterministic; its thresholds are the
embedder's, in its manifest (`GroupingParams`), and are cosine distances (1 − cosine
similarity).

- **Groups of unnamed faces** are density clusters. Two faces at most 0.5 apart are
  neighbours; a face with at least three neighbours, itself included, is a core; cores
  that are neighbours are one group; any other face joins its nearest core neighbour's
  group, else none. A group starts only where three faces are close to each other.
  SFace's own threshold for one person is a similarity of 0.363; linking is stricter
  because a chain of looser links joins strangers.
- **Suggestions** are never names: a face is suggested for a person when its two
  nearest confirmed faces of theirs (one when they have one) are each within 0.6, and
  their mean distance is smaller by 0.05 than the next person's. A face rejected for a
  person is never suggested for them and doesn't stand in another's way.
- Faces under 64 pixels on their shorter side are kept and shown but neither grouped
  nor suggested.

`Grouper` keeps each face's neighbours: a scan's batch costs a distance to each face
there, a large insert is shared between threads, and naming or deleting a face costs its
neighbours. The groups read off the neighbours are the same however they were built,
which the tests check against grouping everything at once. A group keeps its id while
most of its faces do; new groups get ids never given before. Measured with synthetic
faces on the same computer: 20,000 faces grouped from nothing in 0.75 s of distances
and 0.5 s of groups and suggestions; a batch of 32 more in 20 ms and 0.1 s. The
distances grow with the square of the faces: 100,000 would take about 20 s from
nothing.
The thresholds are first values, to be tuned on real libraries.

## In the catalog

The catalog's tables and what Export as Catalog and Import from Another Catalog do with
them are in [catalogs](catalogs.md#people). Its operations (`Catalog::save_face_scans`,
`faces`, `face_scans`, `people`, `person_named`, `confirm_faces`, `unname_faces`,
`reject_faces`, `save_face_grouping`, `merge_people`, `delete_person`,
`delete_face_data`) each run in one transaction, and the ones the background calls
check that what they would change still holds: a photo gone keeps nothing, a file
scanned already as it is changes nothing, and a suggestion never replaces a name or
comes back once rejected.
