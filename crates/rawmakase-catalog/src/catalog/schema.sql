-- Every table of a RAWmakase catalog (SQLite application id 0x4f4d4152,
-- user_version 1). Idempotent: `Catalog::create` runs it on a new file and
-- `Catalog::open` on every open, so a catalog from an earlier release gains the
-- tables added since. Tables are only ever added; a change to an existing one
-- needs a new user_version and a migration.

CREATE TABLE IF NOT EXISTS sources (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    imported_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    original_size INTEGER NOT NULL,
    original_catalog BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS roots (
    id INTEGER PRIMARY KEY,
    original_path TEXT NOT NULL,
    mapped_path TEXT
);

CREATE TABLE IF NOT EXISTS folders (
    id INTEGER PRIMARY KEY,
    root INTEGER NOT NULL REFERENCES roots(id),
    relative_path TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS photos (
    id INTEGER PRIMARY KEY,
    folder INTEGER NOT NULL REFERENCES folders(id),
    filename TEXT NOT NULL,
    original_path TEXT NOT NULL,
    captured TEXT NOT NULL DEFAULT '',
    rating INTEGER NOT NULL DEFAULT 0 CHECK(rating BETWEEN 0 AND 5),
    flag INTEGER NOT NULL DEFAULT 0 CHECK(flag BETWEEN -1 AND 1),
    label TEXT NOT NULL DEFAULT '',
    format TEXT NOT NULL DEFAULT '',
    copy_name TEXT NOT NULL DEFAULT '',
    master_id INTEGER,
    orientation TEXT,
    lightroom_develop TEXT,
    recipe TEXT,
    export_options TEXT,
    identity TEXT,
    edited_at TEXT
);

CREATE INDEX IF NOT EXISTS photos_folder ON photos(folder);

CREATE INDEX IF NOT EXISTS photos_captured ON photos(captured);

CREATE INDEX IF NOT EXISTS photos_master ON photos(master_id);

CREATE TABLE IF NOT EXISTS collections (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    parent INTEGER,
    kind TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS collection_photos (
    collection INTEGER NOT NULL REFERENCES collections(id),
    photo INTEGER NOT NULL REFERENCES photos(id),
    position TEXT,
    PRIMARY KEY(collection,photo)
);
CREATE INDEX IF NOT EXISTS collection_photos_photo ON collection_photos(photo);

-- A collection's sort, as Lightroom's sortType and sortDirection strings.
-- A row is only written when a sort is chosen (or imported), so a missing
-- one means "never chosen".
CREATE TABLE IF NOT EXISTS collection_options (
    collection INTEGER PRIMARY KEY REFERENCES collections(id),
    sort TEXT NOT NULL,
    direction TEXT NOT NULL
);

-- A smart collection's rules: `rules` in RAWmakase's JSON form of version
-- `format` (JSON null when they could not be read), and `lightroom` the text
-- Lightroom had, kept verbatim when imported.
CREATE TABLE IF NOT EXISTS smart_collection_rules (
    collection INTEGER PRIMARY KEY REFERENCES collections(id),
    rules TEXT NOT NULL,
    format INTEGER NOT NULL,
    lightroom TEXT
);

CREATE TABLE IF NOT EXISTS keywords (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    parent INTEGER
);

-- A keyword's synonyms, as Lightroom keeps them; smart collections'
-- keyword rules match them. `meta.keyword_synonyms` says whether they are
-- known.
CREATE TABLE IF NOT EXISTS keyword_synonyms (
    keyword INTEGER NOT NULL REFERENCES keywords(id),
    name TEXT NOT NULL,
    PRIMARY KEY(keyword, name)
);

CREATE TABLE IF NOT EXISTS photo_keywords (
    photo INTEGER NOT NULL REFERENCES photos(id),
    keyword INTEGER NOT NULL REFERENCES keywords(id),
    PRIMARY KEY(photo,keyword)
);

CREATE TABLE IF NOT EXISTS folder_mappings (
    folder INTEGER PRIMARY KEY REFERENCES folders(id),
    path TEXT NOT NULL
);

-- Added after version 1 shipped.

-- Lightroom's develop history per photo: one full settings snapshot per step.
CREATE TABLE IF NOT EXISTS lightroom_history (
    photo INTEGER NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    created REAL,
    text TEXT NOT NULL,
    PRIMARY KEY(photo, position)
);

-- Spots and masks of a photo's edit (experimental), as `LocalEdits` JSON: kept out
-- of the recipe column so releases before them still read every edit.
CREATE TABLE IF NOT EXISTS local_edits (
    photo INTEGER PRIMARY KEY,
    data TEXT NOT NULL
);

-- A photo's Develop History (see `develop_history`), saved with its edit.
CREATE TABLE IF NOT EXISTS develop_history (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    data BLOB NOT NULL
);

-- Develop Snapshots (see `snapshots`): a RAWmakase recipe as JSON, or Lightroom's
-- settings text for snapshots imported from Lightroom.
CREATE TABLE IF NOT EXISTS develop_snapshots (
    id INTEGER PRIMARY KEY,
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    recipe TEXT,
    lightroom BLOB
);
CREATE INDEX IF NOT EXISTS develop_snapshots_photo ON develop_snapshots(photo);

-- Compressed bitmaps referenced by hash from saved recipes (see `storage::bitmaps`).
CREATE TABLE IF NOT EXISTS bitmaps (
    hash TEXT PRIMARY KEY,
    data BLOB NOT NULL
);

-- Camera profiles, Lensfun calibrations and looks' Lightroom settings stored once
-- and named by content from saved recipes (see `storage::recipe_assets`); `data` is
-- the zlib-compressed canonical JSON. Format 7 and later.
CREATE TABLE IF NOT EXISTS recipe_assets (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    data BLOB NOT NULL
);

-- Camera settings and size of a photo, from the Lightroom catalog it came from
-- or read from its file; a row of NULLs records a file that had none.
CREATE TABLE IF NOT EXISTS photo_info (
    photo INTEGER PRIMARY KEY,
    camera TEXT,
    lens TEXT,
    focal REAL,
    aperture REAL,
    exposure REAL,
    iso REAL,
    width INTEGER,
    height INTEGER
);

-- The file a master photo was, to find it once it is moved or renamed outside
-- RAWmakase (see `storage::FileChecksum`). Read in the background.
CREATE TABLE IF NOT EXISTS photo_checksums (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    size INTEGER NOT NULL,
    quick_hash TEXT NOT NULL,     -- SHA-256 of the size and three 64 KiB blocks, hex
    full_hash TEXT,               -- SHA-256 of the file, hex; NULL until read
    identity TEXT NOT NULL,       -- Identity JSON of the version read
    version INTEGER NOT NULL      -- of the hashing; another version is read again
);
CREATE INDEX IF NOT EXISTS photo_checksums_quick ON photo_checksums(size, quick_hash);

-- Each master photo's editable preview (docs/editable-previews.md): a reduced
-- copy of its original, built while the original was online, which Develop
-- edits the photo from while it is offline. Virtual copies share their
-- master's. The file is RAWmakase's own, in the catalog's copies folder;
-- the catalog records it and never decodes it.
CREATE TABLE IF NOT EXISTS editable_previews (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE, -- the master
    file TEXT NOT NULL,            -- file name in the catalog's copies folder
    format TEXT NOT NULL,          -- 'rawmakase-dng-1'; an importer adds its own
    original TEXT NOT NULL,        -- the original's Identity JSON, as recorded
    out_of_date INTEGER NOT NULL DEFAULT 0,
    built_at TEXT NOT NULL
);

-- Where the photo falls in its camera's sequences (see `sequences`), read
-- from the master's file in the background: a burst id, or a frame number
-- (0 for a single shot); a row of NULLs records a file that said nothing.
-- Kept for the file of that size and modification time; read again when
-- the file differs or under another `version` of the reader.
CREATE TABLE IF NOT EXISTS photo_sequences (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    camera TEXT,                  -- make, model and body serial number
    burst TEXT,
    frame INTEGER,
    size INTEGER NOT NULL,
    modified_ns INTEGER NOT NULL, -- since the Unix epoch
    version INTEGER NOT NULL
);

-- Which Add Photo Folder, Synchronize, Import Photos or Import from Another
-- Catalog added each photo; Previous Import is the newest batch.
CREATE TABLE IF NOT EXISTS import_batches (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    kind TEXT NOT NULL            -- 'add', 'sync', 'copy' or 'catalog'
);
CREATE TABLE IF NOT EXISTS photo_imports (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    batch INTEGER NOT NULL REFERENCES import_batches(id)
);
CREATE INDEX IF NOT EXISTS photo_imports_batch ON photo_imports(batch);
-- Batches added with Stack Camera Bursts on, whose bursts are not stacked
-- yet: a row goes in the transaction that stacks them. `seconds` is the
-- longest gap between frames a camera didn't number (continuous drive).
CREATE TABLE IF NOT EXISTS import_burst_stacks (
    batch INTEGER PRIMARY KEY REFERENCES import_batches(id) ON DELETE CASCADE,
    seconds REAL NOT NULL
);

-- What a master photo was when it entered the catalog, for Import Photos'
-- suspected duplicates and the Original filename token: its file's name then,
-- its size and the capture time its file's EXIF gives. Written with the
-- photo; `exif_captured` is filled in by the background read of capture times
-- (`exif_read` 0 until read; 1 with a NULL `exif_captured` when the file has
-- none). Kept apart from `photos.captured`, which the user and XMP may set.
-- Photos added by releases before it have no row.
CREATE TABLE IF NOT EXISTS photo_import_facts (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    original_name TEXT NOT NULL,
    exif_captured TEXT,
    size INTEGER,
    exif_read INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS photo_import_facts_exif_read ON photo_import_facts(exif_read, photo);

-- Numbers the catalog hands out once, by name: `import_number`, the last
-- Import # an Import Photos run took.
CREATE TABLE IF NOT EXISTS catalog_counters (
    name TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);

-- Facts about the catalog itself, by name.
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Descriptive metadata set in RAWmakase or imported, per photo: a virtual copy
-- keeps its own rows, never its master's. A field with no row is the file's
-- own. Rows go with their photo, also when a release that does not know these
-- tables removes it, so a photo an older release gives the id to inherits
-- nothing (this release never gives a photo's id out again: `photo_id_high`).

-- Whether a field (title, caption, creator, copyright) is set or cleared.
CREATE TABLE IF NOT EXISTS photo_fields (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('set', 'cleared')),
    PRIMARY KEY(photo, field)
);

-- The languages of a set title, caption or copyright: "x-default" and any
-- others imported, in their order (the first is the default when there is
-- no "x-default").
CREATE TABLE IF NOT EXISTS photo_text (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    lang TEXT NOT NULL,
    position INTEGER NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY(photo, field, lang)
);

-- A set creator's names, in order.
CREATE TABLE IF NOT EXISTS photo_creators (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY(photo, position)
);

-- A capture time from elsewhere than the file (a Lightroom catalog, a
-- sidecar): local "YYYY-MM-DDTHH:MM:SS", the subsecond digits as read, and
-- the offset ("+02:00") when known. `photos.captured` is the sort key.
CREATE TABLE IF NOT EXISTS photo_capture (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    captured TEXT NOT NULL,
    subsec TEXT,
    "offset" TEXT
);

-- A location from elsewhere than the file, or the file's cleared.
CREATE TABLE IF NOT EXISTS photo_location (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    lat REAL,
    lon REAL,
    alt REAL,
    cleared INTEGER NOT NULL DEFAULT 0
);

-- A photo's note: text for the photographer, kept in the catalog only and
-- never written to an exported file or a sidecar. A virtual copy has its own.
-- No row when there is none.
CREATE TABLE IF NOT EXISTS photo_notes (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    text TEXT NOT NULL
);

-- Keywords are looked up by parent and name; not unique, as Lightroom
-- catalogs can hold duplicates.
CREATE INDEX IF NOT EXISTS keywords_parent_name ON keywords(parent, name);

-- Lightroom's export options of a keyword, where one is off: Include on
-- Export (`include`) and Export Containing Keywords (`parents`). A keyword
-- with no row exports with its parents.
CREATE TABLE IF NOT EXISTS keyword_export (
    keyword INTEGER PRIMARY KEY REFERENCES keywords(id) ON DELETE CASCADE,
    include INTEGER NOT NULL,
    parents INTEGER NOT NULL
);

-- When a keyword was last given to a photo by hand, as Lightroom's
-- `lastApplied`: a number that grows with each, so Recent Keywords lists the
-- latest. New without a format change; older releases ignore it.
CREATE TABLE IF NOT EXISTS keyword_applied (
    keyword INTEGER PRIMARY KEY REFERENCES keywords(id) ON DELETE CASCADE,
    applied INTEGER NOT NULL
);

-- Where each computer finds the catalog's folders (see `locations`). The
-- legacy `roots.mapped_path` and `folder_mappings` stay as releases before
-- these tables read them, and are still written.

-- A computer that opened the catalog: a random id made once per install,
-- and a name to show. `adopted_at` records when it copied the legacy
-- mappings into its own rows; from then on they no longer apply to it.
CREATE TABLE IF NOT EXISTS computers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    adopted_at TEXT
);

-- A folder's logical path in its root: names joined by '/'. No system allows
-- '/' in a name, so a '\' here is always part of one.
CREATE TABLE IF NOT EXISTS folder_paths (
    folder INTEGER PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS folder_paths_path ON folder_paths(path);

-- Where a root ('') or a folder and its subfolders (a logical path) are on
-- one computer.
CREATE TABLE IF NOT EXISTS folder_locations (
    root INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    computer TEXT NOT NULL REFERENCES computers(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    PRIMARY KEY(root, relative_path, computer)
);

-- File operations' journal (see `file_ops::journal`): what RAWmakase was
-- moving, renaming or trashing on disk, written before each step, so an
-- operation a crash cut short is finished or reported, never guessed.
-- Releases before it ignore these tables.

-- One item of an operation: a photo with its virtual copies and companion
-- files, or one folder. `state` is planned, restoring, committed (copied
-- to another volume and the catalog following, its originals still to go
-- to the Trash), no_change, needs_recovery, kept or done; `preconditions`
-- (JSON) is what must still hold of the catalog for the item to go on: its
-- photos, their digests, folders and resolved paths.
CREATE TABLE IF NOT EXISTS file_operations (
    id INTEGER PRIMARY KEY,
    batch TEXT NOT NULL,
    computer TEXT NOT NULL REFERENCES computers(id),
    kind TEXT NOT NULL,
    state TEXT NOT NULL,
    preconditions TEXT NOT NULL,
    created_at TEXT NOT NULL,
    error TEXT
);
CREATE INDEX IF NOT EXISTS file_operations_batch ON file_operations(batch);
CREATE INDEX IF NOT EXISTS file_operations_state ON file_operations(state);

-- Each file or folder an item touches, in the order it is changed: its
-- exact source and destination, its file object (`fsops::FileId`) and
-- `Identity` (JSON) as planned; `state` is planned, moved, trashed,
-- created or restored (and, for a copy, copying, copied, discarded or
-- original_kept), and `receipt` where the Trash put it.
CREATE TABLE IF NOT EXISTS file_operation_members (
    operation INTEGER NOT NULL REFERENCES file_operations(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL,
    source TEXT NOT NULL,
    destination TEXT,
    file_id TEXT,
    identity TEXT,
    state TEXT NOT NULL,
    receipt TEXT,
    PRIMARY KEY(operation, ordinal)
);

-- A member that is copied to another volume rather than renamed: its
-- partial copy's hidden path in the destination folder (`temp`), the copy's
-- file object once made (`copy_id`), the SHA-256 of the bytes copied once
-- written whole (`content`, hex), the copy's `Identity` (JSON) once the catalog
-- follows it, where the Trash put the copy when the move was undone
-- (`copy_receipt`), and why the original stayed at its source (`kept`).
CREATE TABLE IF NOT EXISTS file_operation_copies (
    operation INTEGER NOT NULL REFERENCES file_operations(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL,
    temp TEXT NOT NULL,
    copy_id TEXT,
    content TEXT,
    copy_identity TEXT,
    copy_receipt TEXT,
    kept TEXT,
    PRIMARY KEY(operation, ordinal)
);

-- Lightroom's folder stacks: photos of one folder grouped under the first
-- (the lowest position, the top), shown as that photo while `collapsed`.
-- Rows go with their photo, also when a release that does not know these
-- tables removes it. A stack is the rows of one `stack` whose photos share
-- a folder: a photo moved to another folder by itself leaves it, and
-- photos moved together stay stacked there (see `stacks`).
CREATE TABLE IF NOT EXISTS stacks (
    id INTEGER PRIMARY KEY,
    collapsed INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS stack_photos (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    stack INTEGER NOT NULL REFERENCES stacks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS stack_photos_stack ON stack_photos(stack);

-- A photo's own id, for extensions and other catalogs (`PhotoUuid`): a
-- random UUID made once for it (a virtual copy gets its own), lowercase and
-- hyphenated, never changed or given to another photo, where a release that
-- ignores `photo_id_high` may give a removed photo's `photos.id` to another. It stays with its row, as the
-- edit does: Set Copy as Master moves none. Copies of a catalog file share
-- them. Photos a release before it adds have none until the next open
-- gives them theirs; the row goes with its photo in every release.
CREATE TABLE IF NOT EXISTS photo_uuids (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    uuid TEXT NOT NULL UNIQUE
);

-- Master photos whose metadata changed while automatic XMP sidecar writing
-- is enabled, waiting to be written to disk. `seq` comes from the monotonic
-- `sidecar_seq` counter in `catalog_counters` and is never reused, so a
-- compare-and-swap delete never drops a newer edit. `fields` is a bitmask
-- of changed field groups (`SidecarFields`), OR-ed on conflict so automatic
-- writes patch only fields changed in RAWmakase.
CREATE TABLE IF NOT EXISTS sidecar_pending (
    photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    fields INTEGER NOT NULL
);

-- People found in photos (see `people`, docs/people.md). New without a format
-- change: releases before them ignore these tables, and faces and scans go
-- with their photo through ON DELETE CASCADE whichever release removes it.
-- Faces' boxes, landmarks and vectors are kept here only, never in XMP.

-- A person, named by their keyword: `keyword` is no foreign key, so a keyword
-- deleted (by a release without people, or by a change Undo puts back)
-- leaves the person to come back with it; keyword ids are never given again.
CREATE TABLE IF NOT EXISTS people (
    id INTEGER PRIMARY KEY,
    keyword INTEGER NOT NULL UNIQUE,
    cover_face INTEGER,           -- a face of theirs to show; no foreign key
    hidden INTEGER NOT NULL DEFAULT 0
);

-- Every keyword a person was ever named by, kept when the person goes (Remove
-- Person, a merge, Delete All Face Data), so export's Remove Person Info still
-- leaves it out. No foreign key, as `people.keyword`: keyword ids are never
-- given again.
CREATE TABLE IF NOT EXISTS person_keywords (
    keyword INTEGER PRIMARY KEY
);

-- A face found in a master photo's file by `model` (the models and their
-- version): its box (`x`, `y`, `w`, `h`) as fractions of the image's width
-- and height, the photo's preview turned upright by its file's orientation, the detector's `score`, the box's
-- shorter side in the pixels of the image analysed (`pixels`), the five
-- landmarks in the same frame and the model's unit vector, both as
-- little-endian 32-bit floats. `person` is who a person said it is
-- ('confirmed') or grouping thinks it is ('suggested'), NULL while
-- 'unnamed'; `cluster` is the group of unnamed faces it is in. `name` is,
-- for a face region another application named (model 'mwg-rs', never a
-- person's), that name; for a face found, the name such
-- a region where it is gives it, for the user to confirm, and '' once the
-- user decided otherwise.
CREATE TABLE IF NOT EXISTS faces (
    id INTEGER PRIMARY KEY,
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    x REAL NOT NULL,
    y REAL NOT NULL,
    w REAL NOT NULL,
    h REAL NOT NULL,
    score REAL NOT NULL,
    pixels REAL NOT NULL,
    landmarks BLOB NOT NULL,
    embedding BLOB NOT NULL,
    person INTEGER REFERENCES people(id),
    state TEXT NOT NULL CHECK(state IN ('unnamed', 'suggested', 'confirmed')),
    cluster INTEGER,
    name TEXT
);
CREATE INDEX IF NOT EXISTS faces_photo ON faces(photo, model);
CREATE INDEX IF NOT EXISTS faces_person ON faces(person);

-- A face a person said is not `person`: never suggested for them again.
CREATE TABLE IF NOT EXISTS face_rejections (
    face INTEGER NOT NULL REFERENCES faces(id) ON DELETE CASCADE,
    person INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    PRIMARY KEY(face, person)
);

-- Which file of a master photo `model` last scanned (`identity`, the file's
-- Identity JSON): one that differs now is scanned again.
CREATE TABLE IF NOT EXISTS face_scans (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    identity TEXT NOT NULL,
    width INTEGER,                -- of the image the faces were found in
    height INTEGER,
    PRIMARY KEY(photo, model)
);

-- A person's keyword naming a face gave a photo, which unnaming it takes back:
-- one the photo had already, or was given by hand, is never taken off.
CREATE TABLE IF NOT EXISTS face_keywords (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    keyword INTEGER NOT NULL REFERENCES keywords(id) ON DELETE CASCADE,
    PRIMARY KEY(photo, keyword)
);
-- Whatever takes a keyword off a photo (by hand, an Undo, Read Metadata from
-- Files, a release without people) makes it no longer naming's to take back.
CREATE TRIGGER IF NOT EXISTS photo_keywords_face_keywords AFTER DELETE ON photo_keywords
BEGIN
    DELETE FROM face_keywords WHERE photo = OLD.photo AND keyword = OLD.keyword;
END;

-- Non-XMP companion files paired with a master photo (RAW+JPEG sidecars, and
-- Lightroom-imported THM, WAV, and MP3 companions). Stores bare extensions
-- without a leading dot, preserving exact on-disk casing, at most one entry
-- per ASCII-lowercased extension per master photo. Never stores `xmp`.
CREATE TABLE IF NOT EXISTS photo_sidecars (
    photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    extension TEXT NOT NULL,
    PRIMARY KEY (photo, extension)
);
