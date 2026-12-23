//! People found in photos (docs/catalogs.md#people): the faces a scan found in each master
//! photo's file (`faces`), which file and which models that scan read (`face_scans`),
//! the people faces are named as (`people`), and the faces a person said are not
//! someone (`face_rejections`).
//!
//! A person's name is their keyword's, under a parent keyword *People* when RAWmakase
//! makes it, so search, the Keyword List, smart collections and export see people as
//! keywords; confirming a face gives its photo that keyword. The faces' boxes, scores,
//! landmarks and vectors stay in the catalog: nothing here goes into XMP.
//!
//! Faces are found by the models the caller names (`model`, the pair and its version),
//! each scan kept with the file's `Identity`; faces of other models are never compared
//! with them. Scans, groups and suggestions are written in the background, so each
//! write checks what it would change still holds: a photo gone has nothing kept, a scan
//! of a file already scanned as it is changes nothing, and a suggestion never replaces
//! a name a person gave or comes back once rejected.
use super::db::{Reads, Write, sql};
use super::value::row;
use super::{Catalog, PhotoId};
use crate::storage::Identity;
use crate::xmp::sidecar::SidecarFields;
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The parent keyword a person's keyword is made under.
pub const PEOPLE_KEYWORD: &str = "People";

/// The `meta` key saying whether finding people is on.
const FIND_PEOPLE: &str = "find_people";

/// The `meta` key saying whether the People view is offered for the faces of each
/// Import Photos, once they are found.
const NAME_AFTER_IMPORT: &str = "name_people_after_import";

/// The `meta` key counting how many times all face data was deleted
/// ([`Catalog::delete_face_data`]): rows taken before the last deletion
/// ([`PeopleRows`]) put nothing back, in whichever window they are undone.
const FACE_DATA_DELETIONS: &str = "face_data_deletions";

/// A face's id: never given again, as `faces` numbers its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceId(pub i64);

/// A person's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PersonId(pub i64);

/// A face a scan found, as the models gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundFace {
    /// Left, top, width and height as fractions of the image's width and height, the
    /// photo's preview turned upright by its file's orientation.
    pub bbox: [f32; 4],
    pub score: f32,
    /// The box's shorter side in the pixels of the image analysed.
    pub pixels: f32,
    /// The five landmarks in the same frame as the box.
    pub landmarks: [[f32; 2]; 5],
    /// The embedder's unit vector.
    pub embedding: Vec<f32>,
}

/// The faces in a photo that people are named by, from [`Catalog::named_faces`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NamedFaces {
    /// Each person's name and their face's box: x, y, width and height as
    /// fractions of the upright image the face was found in.
    pub faces: Vec<(String, [f32; 4])>,
    /// The width and height of that image, when the scan recorded them.
    pub found: Option<(u32, u32)>,
}

/// What one scan of a photo's file found.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceScan {
    /// The photo, or one of its virtual copies: faces are kept with the master.
    pub photo: PhotoId,
    /// The models that found them ([`StoredFace::model`]).
    pub model: String,
    /// The file as it was read, the same before and after.
    pub identity: Identity,
    /// The width and height in pixels of the image the faces were found in (the
    /// preview, upright): the frame their boxes are fractions of.
    pub size: (u32, u32),
    /// The EXIF orientation (1 to 8) the image was turned upright by, as its decoding
    /// applied it; `None` when it isn't known. Face regions read from files, in the
    /// frame as stored, are turned by it to meet the faces found, and none are when
    /// it isn't known.
    pub orientation: Option<u8>,
    pub faces: Vec<FoundFace>,
}

/// Whether a face is anyone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceState {
    Unnamed,
    /// Grouping thinks it is [`StoredFace::person`]; nobody said so.
    Suggested,
    /// A person said it is [`StoredFace::person`].
    Confirmed,
}

impl FaceState {
    /// The state as `faces.state` holds it.
    fn parse(text: &str) -> Option<Self> {
        match text {
            "unnamed" => Some(Self::Unnamed),
            "suggested" => Some(Self::Suggested),
            "confirmed" => Some(Self::Confirmed),
            _ => None,
        }
    }
}

/// A face as the catalog keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredFace {
    pub id: FaceId,
    /// The master photo it was found in.
    pub photo: PhotoId,
    pub model: String,
    pub bbox: [f32; 4],
    pub score: f32,
    pub pixels: f32,
    pub landmarks: [[f32; 2]; 5],
    pub embedding: Vec<f32>,
    pub person: Option<PersonId>,
    pub state: FaceState,
    /// Its group of unnamed faces, as grouping last left it.
    pub cluster: Option<i64>,
}

/// A person, named by their keyword.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: PersonId,
    pub keyword: i64,
    /// The keyword's name.
    pub name: String,
    /// The face shown for them, when one was chosen and is still theirs.
    pub cover: Option<FaceId>,
    pub hidden: bool,
    /// Their confirmed faces the models asked for found, and the photos those are in.
    pub faces: usize,
    pub photos: usize,
}

/// The faces a write of scans added and took away, for grouping to follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedScans {
    pub added: Vec<FaceId>,
    pub removed: Vec<FaceId>,
    /// The rejections the faces added took over from the faces they were found
    /// again as.
    pub rejected: Vec<(FaceId, PersonId)>,
    /// Finding people was off when the scans came (turned off, or all face data
    /// deleted, perhaps in another window): nothing was kept.
    pub off: bool,
    /// The photos whose person keyword naming gave was taken off because the face
    /// named was not found again, for their keywords to be listed again.
    pub untagged: Vec<PhotoId>,
}

/// A face's box on a rescan has to overlap the old one by this much (intersection over
/// union) to take over its name and rejections.
const SAME_FACE: f32 = 0.5;

/// A face found has to overlap a region another application named by this much to
/// take its name: applications draw regions around faces less tightly.
const REGION_FACE: f64 = 0.3;

/// The model face regions read from files are kept under: hints, in the frame of the
/// image as stored, that name the faces a scan finds there; never grouped or shown.
pub(super) const MWG: &str = "mwg-rs";

impl Catalog {
    /// The scans on record for `model`, by master: the file each read. A master
    /// missing, or whose file differs now, is to be scanned.
    pub fn face_scans(&self, model: &str) -> Result<HashMap<PhotoId, Identity>> {
        row! {
            struct Row {
                photo: PhotoId,
                identity: String,
            }
        }
        let rows: Vec<Row> = self.db.read(
            sql!("SELECT photo, identity FROM face_scans WHERE model=?"),
            &[&model],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| Some((r.photo, serde_json::from_str(&r.identity).ok()?)))
            .collect())
    }

    /// Records scans in one transaction, each under its photo's master. A photo gone
    /// meanwhile has nothing kept, and a scan of a file the catalog has already
    /// recorded as it is changes nothing. Otherwise the scan's faces replace the
    /// master's faces of that model; a face found where an old one was (their boxes
    /// overlapping by half) keeps the old one's confirmed name and rejections.
    /// Nothing is kept while finding people is off, as the catalog says then.
    pub fn save_face_scans(&mut self, scans: &[FaceScan]) -> Result<SavedScans> {
        self.write_face_scans(scans, None)
    }

    /// [`Catalog::save_face_scans`] for a scan started when all face data had been
    /// deleted `deletions` times ([`Catalog::face_data_deletions`]). Deleted since, in
    /// another window say, nothing is kept, as while finding people is off, even once
    /// it is on again: the faces would come back with the data the user deleted.
    pub fn save_face_scans_since(
        &mut self,
        scans: &[FaceScan],
        deletions: i64,
    ) -> Result<SavedScans> {
        self.write_face_scans(scans, Some(deletions))
    }

    /// How many times all face data has been deleted from this catalog, for a scan to
    /// note when it starts ([`Catalog::save_face_scans_since`]).
    pub fn face_data_deletions(&self) -> Result<i64> {
        face_data_deletions(&self.db)
    }

    fn write_face_scans(
        &mut self,
        scans: &[FaceScan],
        deletions: Option<i64>,
    ) -> Result<SavedScans> {
        self.db.write(|w| {
            let mut saved = SavedScans::default();
            let deleted_since = match deletions {
                Some(deletions) => face_data_deletions(w)? != deletions,
                None => false,
            };
            if deleted_since || !finds_people(w)? {
                saved.off = true;
                return Ok(saved);
            }
            for scan in scans {
                save_scan(w, scan, &mut saved)?;
            }
            Ok(saved)
        })
    }

    /// Whether finding people is on for this catalog: off until a person turns it on.
    /// Kept in the catalog, as its faces are.
    pub fn finds_people(&self) -> Result<bool> {
        Ok(self.meta(FIND_PEOPLE)?.as_deref() == Some("1"))
    }

    /// Turns finding people on or off for this catalog. Off, nothing found is
    /// deleted: [`Catalog::delete_face_data`] does that.
    pub fn set_finds_people(&mut self, on: bool) -> Result<()> {
        self.set_meta(FIND_PEOPLE, if on { "1" } else { "0" })
    }

    /// Whether the faces of each Import Photos are offered for naming once they are
    /// found: off until a person turns it on. Kept in the catalog beside
    /// [`Catalog::finds_people`], and meaning nothing while that is off.
    pub fn names_people_after_import(&self) -> Result<bool> {
        Ok(self.meta(NAME_AFTER_IMPORT)?.as_deref() == Some("1"))
    }

    /// Turns offering the faces of each Import Photos for naming on or off.
    pub fn set_names_people_after_import(&mut self, on: bool) -> Result<()> {
        self.set_meta(NAME_AFTER_IMPORT, if on { "1" } else { "0" })
    }

    /// How many masters `model` scanned, how many faces it found and how many people
    /// there are (one whose keyword was deleted is not counted).
    pub fn face_counts(&self, model: &str) -> Result<(usize, usize, usize)> {
        row! {
            struct Counts {
                scanned: i64,
                faces: i64,
                people: i64,
            }
        }
        let c: Counts = self.db.read_one(
            sql!(
                "SELECT (SELECT count(*) FROM face_scans WHERE model=?1),
                     (SELECT count(*) FROM faces WHERE model=?1),
                     (SELECT count(*) FROM people p JOIN keywords k ON k.id = p.keyword)"
            ),
            &[&model],
        )?;
        Ok((c.scanned as usize, c.faces as usize, c.people as usize))
    }

    /// The keywords people are named by or ever were, whether or not a photo has
    /// them: what export's Remove Person Info leaves out.
    pub fn person_keywords(&self) -> Result<BTreeSet<i64>> {
        person_keywords(&self.db)
    }

    /// Every face `model` found, by id.
    pub fn faces(&self, model: &str) -> Result<Vec<StoredFace>> {
        let mut faces = read_faces(
            &self.db,
            sql!(
                "SELECT id, photo, model, x, y, w, h, score, pixels, landmarks, embedding,
                     person, state, cluster
                 FROM faces WHERE model=? ORDER BY id"
            ),
            &[&model],
        )?;
        unname_people_gone(&self.db, &mut faces)?;
        Ok(faces)
    }

    /// The size of the image each master's scan by `model` read, where it was kept.
    pub fn face_scan_sizes(&self, model: &str) -> Result<HashMap<PhotoId, (u32, u32)>> {
        row! {
            struct Row {
                photo: PhotoId,
                width: Option<u32>,
                height: Option<u32>,
            }
        }
        let rows: Vec<Row> = self.db.read(
            sql!("SELECT photo, width, height FROM face_scans WHERE model=?"),
            &[&model],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| Some((r.photo, (r.width?, r.height?))))
            .collect())
    }

    /// Every face `model` found, by id, without its vector: what is shown of them.
    pub fn faces_shown(&self, model: &str) -> Result<Vec<StoredFace>> {
        row! {
            struct Row {
                id: i64,
                photo: PhotoId,
                model: String,
                x: f64,
                y: f64,
                w: f64,
                h: f64,
                score: f64,
                pixels: f64,
                landmarks: Vec<u8>,
                person: Option<i64>,
                state: String,
                cluster: Option<i64>,
            }
        }
        let rows: Vec<Row> = self.db.read(
            sql!(
                "SELECT id, photo, model, x, y, w, h, score, pixels, landmarks, person, state,
                     cluster
                 FROM faces WHERE model=? ORDER BY id"
            ),
            &[&model],
        )?;
        let mut faces: Vec<StoredFace> = rows
            .into_iter()
            .filter_map(|r| {
                let points = read_floats(&r.landmarks).filter(|p| p.len() == 10)?;
                let mut landmarks = [[0.0f32; 2]; 5];
                for (n, point) in landmarks.iter_mut().enumerate() {
                    *point = [points[2 * n], points[2 * n + 1]];
                }
                Some(StoredFace {
                    id: FaceId(r.id),
                    photo: r.photo,
                    model: r.model,
                    bbox: [r.x as f32, r.y as f32, r.w as f32, r.h as f32],
                    score: r.score as f32,
                    pixels: r.pixels as f32,
                    landmarks,
                    embedding: Vec::new(),
                    person: r.person.map(PersonId),
                    state: FaceState::parse(&r.state)?,
                    cluster: r.cluster,
                })
            })
            .collect();
        unname_people_gone(&self.db, &mut faces)?;
        Ok(faces)
    }

    /// The faces `model` found that a face region another application named suggests
    /// a name for, with that name, until the user names them or decides otherwise, and
    /// while the region is still there.
    pub fn faces_named_elsewhere(&self, model: &str) -> Result<HashMap<FaceId, String>> {
        row! {
            struct Row {
                id: i64,
                photo: PhotoId,
                name: String,
            }
        }
        let suggested: Vec<Row> = self.db.read(
            sql!(
                "SELECT id, photo, name FROM faces
                 WHERE model=? AND state<>'confirmed' AND name IS NOT NULL AND name<>''
                 ORDER BY id"
            ),
            &[&model],
        )?;
        row! {
            struct Region {
                photo: PhotoId,
                name: String,
            }
        }
        let regions: Vec<Region> = self.db.read(
            sql!(
                "SELECT photo, name FROM faces
                 WHERE model = 'mwg-rs' AND name IS NOT NULL AND name<>''
                 ORDER BY id"
            ),
            &[],
        )?;
        // Each photo's regions by name as keywords compare them, whatever the case:
        // the name shown is the region's as it is now.
        let mut live: HashMap<(PhotoId, String), String> = HashMap::new();
        for r in regions {
            live.entry((r.photo, crate::metadata::keyword_key(&r.name)))
                .or_insert(r.name);
        }
        Ok(suggested
            .into_iter()
            .filter_map(|f| {
                let name = live.get(&(f.photo, crate::metadata::keyword_key(&f.name)))?;
                Some((FaceId(f.id), name.clone()))
            })
            .collect())
    }

    /// Faces `ids`, those still there, by id.
    pub fn faces_with_ids(&self, ids: &[FaceId]) -> Result<Vec<StoredFace>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.extend(read_faces(
                &self.db,
                sql!(
                    "SELECT id, photo, model, x, y, w, h, score, pixels, landmarks, embedding,
                         person, state, cluster
                     FROM faces WHERE id=?"
                ),
                &[&id.0],
            )?);
        }
        out.sort_by_key(|f| f.id);
        unname_people_gone(&self.db, &mut out)?;
        Ok(out)
    }

    /// The faces of `photo`'s master that `model` found and a person was named by,
    /// while `photo` has the person's keyword and it is included on export: what an
    /// export writes as regions, never a name its keywords leave out.
    pub fn named_faces(&self, photo: PhotoId, model: &str) -> Result<NamedFaces> {
        named_faces(&self.db, photo, model)
    }

    /// The faces found in `photo`'s master, of every model, by id.
    pub fn faces_in(&self, photo: PhotoId) -> Result<Vec<StoredFace>> {
        let mut faces = read_faces(
            &self.db,
            sql!(
                "SELECT f.id, f.photo, f.model, f.x, f.y, f.w, f.h, f.score, f.pixels,
                     f.landmarks, f.embedding, f.person, f.state, f.cluster
                 FROM faces f JOIN photos p ON f.photo = COALESCE(p.master_id, p.id)
                 WHERE p.id=? ORDER BY f.id"
            ),
            &[&photo],
        )?;
        unname_people_gone(&self.db, &mut faces)?;
        Ok(faces)
    }

    /// Every face and person a person said are not one.
    pub fn face_rejections(&self) -> Result<Vec<(FaceId, PersonId)>> {
        row! {
            struct Row {
                face: i64,
                person: i64,
            }
        }
        let rows: Vec<Row> = self.db.read(
            sql!("SELECT face, person FROM face_rejections ORDER BY face, person"),
            &[],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| (FaceId(r.face), PersonId(r.person)))
            .collect())
    }

    /// Every person whose keyword is in the catalog, by name, with their faces and
    /// photos as `model` found them. One whose keyword was deleted is left out until
    /// an Undo puts it back.
    pub fn people(&self, model: &str) -> Result<Vec<Person>> {
        row! {
            struct Row {
                id: i64,
                keyword: i64,
                name: String,
                cover: Option<i64>,
                hidden: bool,
                faces: i64,
                photos: i64,
            }
        }
        let rows: Vec<Row> = self.db.read(
            sql!(
                "SELECT p.id, p.keyword, k.name,
                     (SELECT f.id FROM faces f WHERE f.id = p.cover_face AND f.person = p.id
                      AND f.state = 'confirmed'),
                     p.hidden,
                     (SELECT count(*) FROM faces f WHERE f.person = p.id
                      AND f.state = 'confirmed' AND f.model = ?1),
                     (SELECT count(DISTINCT f.photo) FROM faces f WHERE f.person = p.id
                      AND f.state = 'confirmed' AND f.model = ?1)
                 FROM people p JOIN keywords k ON k.id = p.keyword
                 ORDER BY k.name, p.id"
            ),
            &[&model],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| Person {
                id: PersonId(r.id),
                keyword: r.keyword,
                name: r.name,
                cover: r.cover.map(FaceId),
                hidden: r.hidden,
                faces: r.faces as usize,
                photos: r.photos as usize,
            })
            .collect())
    }

    /// The person named `name`: the one whose keyword has that name, ignoring case,
    /// else a new one with the keyword *People* › `name` (under the top-level
    /// *People*), made where there is none. Naming a group with a person's name joins
    /// it to them.
    pub fn person_named(&mut self, name: &str) -> Result<PersonId> {
        let name = crate::metadata::keyword_name(name);
        super::keywords::check_name(&name)?;
        self.db.write(|w| {
            let (person, keyword, made) = resolve_person(w, &name)?;
            if made {
                insert_person(w, person, keyword)?;
            }
            Ok(person)
        })
    }

    /// Names faces `faces` as the person named `name` ([`Catalog::person_named`]),
    /// made where there is none: one step for Undo.
    pub fn name_faces(&mut self, faces: &[FaceId], name: &str) -> Result<(PersonId, PeopleChange)> {
        let name = crate::metadata::keyword_name(name);
        super::keywords::check_name(&name)?;
        self.db.write(|w| {
            // Faces a rescan replaced meanwhile are left out. Given faces but none
            // left, there is nobody to name: no person or keyword is made for a name
            // no face has. Given none, the person is made alone, as asked.
            let mut there = Vec::with_capacity(faces.len());
            for face in faces {
                if face_row(w, *face)?.is_some() {
                    there.push(*face);
                }
            }
            if there.is_empty() && !faces.is_empty() {
                return Err(FacesChanged.into());
            }
            let faces = &there[..];
            // Someone of that name first; then, for a name a region suggested, the
            // photo's own person keyword of that name; then as naming finds one.
            let (person, keyword, made) = match person_of_name(w, &name)? {
                Some(found) => found,
                None => match named_elsewhere(w, faces, &name)? {
                    Some(keyword) => person_of_keyword(w, keyword)?,
                    None => resolve_person(w, &name)?,
                },
            };
            let scope = scope_of(w, faces, &[person], &[keyword])?;
            let before = snapshot(w, &scope)?;
            if made {
                insert_person(w, person, keyword)?;
            }
            confirm(w, faces, person)?;
            Ok((person, PeopleChange::of(before, snapshot(w, &scope)?)))
        })
    }

    /// Names faces `faces` as `person`: confirmed, out of their groups, no longer
    /// rejected for them, and their photos given the person's keyword. Faces gone
    /// meanwhile are left out.
    pub fn confirm_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<PeopleChange> {
        self.db.write(|w| {
            keyword_of(w, person)?;
            changing(w, faces, &[person], |w| confirm(w, faces, person))
        })
    }

    /// Makes faces `faces` nobody's: a confirmed face's photo loses the person's keyword
    /// when no other face in it is theirs.
    pub fn unname_faces(&mut self, faces: &[FaceId]) -> Result<PeopleChange> {
        self.db.write(|w| {
            changing(w, faces, &[], |w| {
                for face in faces {
                    if let Some(was) = face_row(w, *face)? {
                        unname(w, *face, &was)?;
                    }
                }
                Ok(())
            })
        })
    }

    /// Remembers that faces `faces` are not `person`: never suggested for them again,
    /// and nobody's if they were theirs.
    pub fn reject_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<PeopleChange> {
        self.db.write(|w| {
            keyword_of(w, person)?;
            changing(w, faces, &[person], |w| {
                for face in faces {
                    let Some(was) = face_row(w, *face)? else {
                        continue;
                    };
                    if was.person == Some(person) {
                        unname(w, *face, &was)?;
                    }
                    // Not them: a region suggesting their name is no longer heeded.
                    // Names compare as keywords do, whatever the case of any letter.
                    let suggested: Option<Option<String>> =
                        w.read_optional(sql!("SELECT name FROM faces WHERE id=?"), &[&face.0])?;
                    let theirs: Option<String> = w.read_optional(
                        sql!(
                            "SELECT k.name FROM people p JOIN keywords k ON k.id = p.keyword
                             WHERE p.id=?"
                        ),
                        &[&person.0],
                    )?;
                    if let (Some(Some(suggested)), Some(theirs)) = (suggested, theirs)
                        && !suggested.is_empty()
                        && crate::metadata::keyword_key(&suggested)
                            == crate::metadata::keyword_key(&theirs)
                    {
                        w.execute(sql!("UPDATE faces SET name='' WHERE id=?"), &[&face.0])?;
                    }
                    w.execute(
                        sql!(
                            "INSERT INTO face_rejections(face, person) VALUES (?, ?)
                             ON CONFLICT DO NOTHING"
                        ),
                        &[&face.0, &person.0],
                    )?;
                }
                Ok(())
            })
        })
    }

    /// Takes back rejections.
    pub fn unreject_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<PeopleChange> {
        self.db.write(|w| {
            changing(w, faces, &[person], |w| {
                for face in faces {
                    w.execute(
                        sql!("DELETE FROM face_rejections WHERE face=? AND person=?"),
                        &[&face.0, &person.0],
                    )?;
                }
                Ok(())
            })
        })
    }

    /// Puts the faces, people, rejections and person keywords `rows` were taken of
    /// back as they were then, in one transaction: Undo and Redo of a
    /// [`PeopleChange`]. Faces and photos gone since are left out. Refused with
    /// [`FaceDataDeleted`] once all face data was deleted after the rows were taken
    /// ([`Catalog::delete_face_data`]).
    pub fn restore_people(&mut self, rows: &PeopleRows) -> Result<Restored> {
        self.db.write(|w| put(w, rows))
    }

    /// Writes grouping's answer for `model`'s faces that are not confirmed: each face's
    /// group (`None` when in none) and suggested person. Only the faces grouping
    /// `known`s are written: one it never read isn't out of its group. A face
    /// confirmed, or rejected for the person, since grouping read the faces keeps what
    /// a person said. A face confirmed as someone whose keyword was deleted, which
    /// reads as unnamed ([`unname_people_gone`]), is given only its group: it stays
    /// theirs for an Undo of the deletion. Nothing is written while finding people is
    /// off, as the catalog says then (another window may have turned it off): `false`
    /// then, `true` once written.
    pub fn save_face_grouping(
        &mut self,
        model: &str,
        known: &BTreeSet<FaceId>,
        groups: &BTreeMap<FaceId, i64>,
        suggestions: &BTreeMap<FaceId, PersonId>,
    ) -> Result<bool> {
        self.db.write(|w| {
            if !finds_people(w)? {
                return Ok(false);
            }
            row! {
                struct Row {
                    id: i64,
                    person: Option<i64>,
                    state: String,
                    cluster: Option<i64>,
                }
            }
            let rows: Vec<Row> = w.read(
                sql!(
                    "SELECT f.id, f.person, f.state, f.cluster FROM faces f
                     WHERE f.model=? AND (f.state<>'confirmed' OR NOT EXISTS
                         (SELECT 1 FROM people p JOIN keywords k ON k.id = p.keyword
                          WHERE p.id = f.person))"
                ),
                &[&model],
            )?;
            for row in rows {
                let face = FaceId(row.id);
                if !known.contains(&face) {
                    continue;
                }
                let cluster = groups.get(&face).copied();
                if row.state == "confirmed" {
                    if row.cluster != cluster {
                        w.execute(
                            sql!("UPDATE faces SET cluster=? WHERE id=? AND state='confirmed'"),
                            &[&cluster, &row.id],
                        )?;
                    }
                    continue;
                }
                let person = suggestions.get(&face).map(|p| p.0);
                let state = if person.is_some() {
                    "suggested"
                } else {
                    "unnamed"
                };
                if (row.cluster, row.person, row.state.as_str()) == (cluster, person, state) {
                    continue;
                }
                w.execute(
                    sql!(
                        "UPDATE faces SET cluster=?1, person=?2, state=?3
                         WHERE id=?4 AND state<>'confirmed'
                         AND NOT EXISTS (SELECT 1 FROM face_rejections r
                             WHERE r.face=?4 AND r.person=?2)
                         AND (?3='unnamed' OR EXISTS (SELECT 1 FROM people p
                             JOIN keywords k ON k.id = p.keyword WHERE p.id=?2))"
                    ),
                    &[&cluster, &person, &state, &row.id],
                )?;
            }
            Ok(true)
        })
    }

    /// Chooses the face shown for `person`, or none.
    pub fn set_person_cover(&mut self, person: PersonId, face: Option<FaceId>) -> Result<()> {
        self.db.write(|w| {
            keyword_of(w, person)?;
            w.execute(
                sql!("UPDATE people SET cover_face=? WHERE id=?"),
                &[&face.map(|f| f.0), &person.0],
            )?;
            Ok(())
        })
    }

    /// Hides `person` from lists of people, or shows them again.
    pub fn set_person_hidden(&mut self, person: PersonId, hidden: bool) -> Result<()> {
        self.db.write(|w| {
            keyword_of(w, person)?;
            w.execute(
                sql!("UPDATE people SET hidden=? WHERE id=?"),
                &[&hidden, &person.0],
            )?;
            Ok(())
        })
    }

    /// Joins person `from` to `into`: `from`'s confirmed faces become `into`'s, their
    /// photos change keyword, its rejections become `into`'s, and `from` is gone. Its
    /// keyword stays in the catalog.
    pub fn merge_people(&mut self, from: PersonId, into: PersonId) -> Result<PeopleChange> {
        ensure!(from != into, "A person can't be merged into themselves");
        self.db.write(|w| {
            let old = keyword_of(w, from)?;
            let new = keyword_of(w, into)?;
            let faces: Vec<FaceId> = w
                .read::<i64>(
                    sql!("SELECT id FROM faces WHERE person=? ORDER BY id"),
                    &[&from.0],
                )?
                .into_iter()
                .map(FaceId)
                .collect();
            let scope = scope_of(w, &faces, &[from, into], &[old, new])?;
            let before = snapshot(w, &scope)?;
            let photos: Vec<PhotoId> = w.read(
                sql!(
                    "SELECT DISTINCT photo FROM faces WHERE person=? AND state='confirmed'
                     ORDER BY photo"
                ),
                &[&from.0],
            )?;
            w.execute(
                sql!("UPDATE faces SET person=? WHERE person=? AND state='confirmed'"),
                &[&into.0, &from.0],
            )?;
            w.execute(
                sql!("UPDATE faces SET person=NULL, state='unnamed' WHERE person=?"),
                &[&from.0],
            )?;
            w.execute(
                sql!(
                    "INSERT INTO face_rejections(face, person)
                     SELECT face, ? FROM face_rejections WHERE person=?
                     ON CONFLICT DO NOTHING"
                ),
                &[&into.0, &from.0],
            )?;
            // A face now theirs is not rejected for them.
            w.execute(
                sql!(
                    "DELETE FROM face_rejections WHERE person=? AND face IN
                     (SELECT id FROM faces WHERE person=? AND state='confirmed')"
                ),
                &[&into.0, &into.0],
            )?;
            w.execute(sql!("DELETE FROM people WHERE id=?"), &[&from.0])?;
            for photo in &photos {
                untag(w, *photo, old)?;
            }
            tag(w, &photos, new)?;
            Ok(PeopleChange::of(before, snapshot(w, &scope)?))
        })
    }

    /// Forgets `person`: their faces are nobody's and their rejections go. Their
    /// keyword stays, on the photos and their virtual copies too, as the user's:
    /// unnaming a face named by it again leaves it there.
    pub fn delete_person(&mut self, person: PersonId) -> Result<PeopleChange> {
        self.db.write(|w| {
            let faces: Vec<FaceId> = w
                .read::<i64>(
                    sql!("SELECT id FROM faces WHERE person=? ORDER BY id"),
                    &[&person.0],
                )?
                .into_iter()
                .map(FaceId)
                .collect();
            let keyword: Option<i64> =
                w.read_optional(sql!("SELECT keyword FROM people WHERE id=?"), &[&person.0])?;
            let mut scope = scope_of(w, &faces, &[person], &[])?;
            // Every photo naming gave their keyword, the virtual copies made since
            // included (Create Virtual Copy copies that), so Undo puts it back there
            // too. One keyword names one person: those are all theirs.
            if let Some(keyword) = keyword {
                let given: Vec<PhotoId> = w.read(
                    sql!("SELECT photo FROM face_keywords WHERE keyword=?"),
                    &[&keyword],
                )?;
                let mut photos: BTreeSet<PhotoId> = scope.photos.into_iter().collect();
                photos.extend(given);
                scope.photos = photos.into_iter().collect();
            }
            let before = snapshot(w, &scope)?;
            // The keyword stays on their photos as the user's, as after Delete All Face
            // Data: no longer naming's to take back. Undo puts that back.
            w.execute(
                sql!("DELETE FROM face_keywords WHERE keyword=?"),
                &[&keyword],
            )?;
            w.execute(
                sql!("UPDATE faces SET person=NULL, state='unnamed' WHERE person=?"),
                &[&person.0],
            )?;
            w.execute(sql!("DELETE FROM people WHERE id=?"), &[&person.0])?;
            Ok(PeopleChange::of(before, snapshot(w, &scope)?))
        })
    }

    /// Deletes every face, scan, rejection and person and turns finding people off,
    /// in one transaction: what finding people kept, gone. People's keywords stay, on
    /// the photos too. Rows taken for Undo before it are refused by
    /// [`Catalog::restore_people`] from then on, in every window.
    pub fn delete_face_data(&mut self) -> Result<()> {
        self.db.write(|w| {
            for statement in [
                sql!("DELETE FROM face_rejections"),
                sql!("DELETE FROM face_keywords"),
                sql!("DELETE FROM faces"),
                sql!("DELETE FROM face_scans"),
                sql!("DELETE FROM people"),
            ] {
                w.execute(statement, &[])?;
            }
            // Every People Undo step taken before is stale, in every window.
            let deletions = face_data_deletions(w)? + 1;
            super::set_meta(w, FACE_DATA_DELETIONS, &deletions.to_string())?;
            // Off with them: a scan never finds faces again unasked.
            super::set_meta(w, FIND_PEOPLE, "0")
        })
    }
}

row! {
    struct PersonRow {
        id: i64,
        keyword: i64,
    }
}

/// The person whose keyword is named `name` (ignoring case), the lowest id first, with
/// their keyword; none when no one has that name.
fn person_of_name(w: &Write<'_>, name: &str) -> Result<Option<(PersonId, i64, bool)>> {
    row! {
        struct Named {
            id: i64,
            keyword: i64,
            name: String,
        }
    }
    let key = crate::metadata::keyword_key(name);
    let people: Vec<Named> = w.read(
        sql!(
            "SELECT p.id, p.keyword, k.name FROM people p JOIN keywords k ON k.id = p.keyword
             ORDER BY p.id"
        ),
        &[],
    )?;
    Ok(people
        .into_iter()
        .find(|p| crate::metadata::keyword_key(&p.name) == key)
        .map(|p| (PersonId(p.id), p.keyword, false)))
}

/// The person of name `name` (keyword-normalised): theirs, or the id a new one gets,
/// with their keyword (found or made) and whether the person is to be made.
fn resolve_person(w: &mut Write<'_>, name: &str) -> Result<(PersonId, i64, bool)> {
    let all = super::keywords::keyword_list(w)?;
    // A person's keyword of that name, then *People* › name, then made there.
    let existing: Vec<PersonRow> =
        w.read(sql!("SELECT id, keyword FROM people ORDER BY id"), &[])?;
    let key = crate::metadata::keyword_key(name);
    let named = existing.iter().find(|p| {
        all.iter()
            .any(|k| k.id == p.keyword && crate::metadata::keyword_key(&k.name) == key)
    });
    if let Some(p) = named {
        return Ok((PersonId(p.id), p.keyword, false));
    }
    // Only under the top-level *People*: a keyword of that name elsewhere ("Places ›
    // Jordan", "Apple") may be anything, and taking it would name a person by it; a
    // *People* inside another keyword ("Events › People") may be anything too.
    let people_key = crate::metadata::keyword_key(PEOPLE_KEYWORD);
    let tops: Vec<&super::keywords::ListedKeyword> = all
        .iter()
        .filter(|k| k.parent.is_none() && crate::metadata::keyword_key(&k.name) == people_key)
        .collect();
    let found = all.iter().find(|k| {
        k.parent.is_some_and(|p| tops.iter().any(|t| t.id == p))
            && crate::metadata::keyword_key(&k.name) == key
    });
    let keyword = match found {
        Some(k) => k.id,
        None => {
            let parent = match tops
                .iter()
                .find(|t| t.name == PEOPLE_KEYWORD)
                .or(tops.first())
            {
                Some(people) => people.id,
                None => {
                    let root = super::keywords::root(w)?;
                    super::keywords::new_keyword(w, PEOPLE_KEYWORD, root)?
                }
            };
            super::keywords::new_keyword(w, name, Some(parent))?
        }
    };
    // A person whose keyword this is already (deleted from the list's view, say):
    // them.
    let holder: Option<i64> =
        w.read_optional(sql!("SELECT id FROM people WHERE keyword=?"), &[&keyword])?;
    if let Some(id) = holder {
        return Ok((PersonId(id), keyword, false));
    }
    Ok((PersonId(highest_id(w, Ids::People)? + 1), keyword, true))
}

/// The keyword the name `name` confirms for faces `faces` where a face region another
/// application named suggested it: the keyword by that name one of their photos has
/// that may be a person's ([`photo_person_keywords`]), as Lightroom names people by
/// flat keywords. None where no face was suggested that name by a region still on its
/// photo, or no photo has one.
fn named_elsewhere(w: &Write<'_>, faces: &[FaceId], name: &str) -> Result<Option<i64>> {
    for face in faces {
        if let Some(keyword) = region_keywords(w, *face, name)?.first() {
            return Ok(Some(*keyword));
        }
    }
    Ok(None)
}

/// The keywords by the name `name` that face `face`'s photo has and that may be a
/// person's ([`photo_person_keywords`]), where a region still on the photo suggested
/// that name for the face; none otherwise.
fn region_keywords(w: &Write<'_>, face: FaceId, name: &str) -> Result<Vec<i64>> {
    row! {
        struct Hinted {
            photo: PhotoId,
            name: Option<String>,
        }
    }
    let key = crate::metadata::keyword_key(name);
    let hinted: Option<Hinted> =
        w.read_optional(sql!("SELECT photo, name FROM faces WHERE id=?"), &[&face.0])?;
    let Some(hinted) = hinted else {
        return Ok(Vec::new());
    };
    if !hinted
        .name
        .is_some_and(|n| crate::metadata::keyword_key(&n) == key)
    {
        return Ok(Vec::new());
    }
    // Only while a region of that name is still on the photo, as
    // [`Catalog::faces_named_elsewhere`] suggests it: one Read Metadata from Files
    // found gone suggests nothing.
    let regions: Vec<String> = w.read(
        sql!(
            "SELECT name FROM faces
             WHERE photo=? AND model = 'mwg-rs' AND name IS NOT NULL AND name<>''"
        ),
        &[&hinted.photo],
    )?;
    if !regions
        .iter()
        .any(|n| crate::metadata::keyword_key(n) == key)
    {
        return Ok(Vec::new());
    }
    photo_person_keywords(w, hinted.photo, name)
}

/// The person named by `keyword`, or the id a new one gets, as [`resolve_person`]
/// answers.
fn person_of_keyword(w: &Write<'_>, keyword: i64) -> Result<(PersonId, i64, bool)> {
    let holder: Option<i64> =
        w.read_optional(sql!("SELECT id FROM people WHERE keyword=?"), &[&keyword])?;
    Ok(match holder {
        Some(id) => (PersonId(id), keyword, false),
        None => (PersonId(highest_id(w, Ids::People)? + 1), keyword, true),
    })
}

fn insert_person(w: &mut Write<'_>, person: PersonId, keyword: i64) -> Result<()> {
    raise_id(w, Ids::People, person.0)?;
    w.execute(
        sql!("INSERT INTO people(id, keyword) VALUES (?, ?)"),
        &[&person.0, &keyword],
    )?;
    mark_person_keyword(w, keyword)
}

/// Notes that `keyword` names a person, for good ([`Catalog::person_keywords`]).
pub(super) fn mark_person_keyword(w: &mut Write<'_>, keyword: i64) -> Result<()> {
    w.execute(
        sql!("INSERT INTO person_keywords(keyword) VALUES (?) ON CONFLICT DO NOTHING"),
        &[&keyword],
    )?;
    Ok(())
}

/// [`Catalog::confirm_faces`] in `w`.
fn confirm(w: &mut Write<'_>, faces: &[FaceId], person: PersonId) -> Result<()> {
    let keyword = keyword_of(w, person)?;
    let name: String = w.read_one(sql!("SELECT name FROM keywords WHERE id=?"), &[&keyword])?;
    let mut photos = Vec::new();
    for face in faces {
        let Some(was) = face_row(w, *face)? else {
            continue;
        };
        // A region there suggested their name: the photo's own keyword of that name
        // (a flat one, as Lightroom names people) is theirs too, so whatever leaves
        // people's keywords out (Remove Person Info) leaves it out.
        for other in region_keywords(w, *face, &name)? {
            if other != keyword {
                mark_person_keyword(w, other)?;
            }
        }
        if was.state == FaceState::Confirmed && was.person != Some(person) {
            unname(w, *face, &was)?;
        }
        // A name a region suggested is settled once the user names the face.
        w.execute(
            sql!(
                "UPDATE faces SET person=?, state='confirmed', cluster=NULL,
                     name=CASE WHEN name IS NULL THEN NULL ELSE '' END
                 WHERE id=?"
            ),
            &[&person.0, &face.0],
        )?;
        w.execute(
            sql!("DELETE FROM face_rejections WHERE face=? AND person=?"),
            &[&face.0, &person.0],
        )?;
        photos.push(was.photo);
    }
    tag(w, &photos, keyword)
}

/// Gives `photos` `keyword` as naming a face does, noting where it is naming that gave
/// it (`face_keywords`): only that is taken back when the face is unnamed. A photo
/// that had it already keeps it as it was given.
fn tag(w: &mut Write<'_>, photos: &[PhotoId], keyword: i64) -> Result<()> {
    let mut tagged = Vec::new();
    for photo in photos {
        if super::descriptive::tag_photo(w, *photo, keyword)? {
            w.execute(
                sql!(
                    "INSERT INTO face_keywords(photo, keyword) VALUES (?, ?)
                     ON CONFLICT DO NOTHING"
                ),
                &[photo, &keyword],
            )?;
            tagged.push(*photo);
        }
    }
    if !tagged.is_empty() {
        super::keywords::stamp_applied(w, keyword)?;
    }
    super::sidecar::enqueue_if_auto(w, &tagged, SidecarFields::KEYWORDS)
}

/// Set Copy as Master moved the faces of `old` to `new`: the keywords of the people
/// named in them go too. `new` is given them as naming gives them; `old` loses only
/// those naming gave it.
pub(super) fn follow_master(w: &mut Write<'_>, new: PhotoId, old: PhotoId) -> Result<()> {
    let keywords: Vec<i64> = w.read(
        sql!(
            "SELECT DISTINCT p.keyword FROM faces f JOIN people p ON p.id = f.person
             JOIN keywords k ON k.id = p.keyword
             WHERE f.photo=? AND f.state='confirmed' ORDER BY p.keyword"
        ),
        &[&new],
    )?;
    for keyword in keywords {
        tag(w, &[new], keyword)?;
        untag(w, old, keyword)?;
    }
    Ok(())
}

/// Takes `keyword` off `photo` if naming a face gave it there, as [`tag`] noted.
/// Says whether the keyword was taken off.
fn untag(w: &mut Write<'_>, photo: PhotoId, keyword: i64) -> Result<bool> {
    let given = w.execute(
        sql!("DELETE FROM face_keywords WHERE photo=? AND keyword=?"),
        &[&photo, &keyword],
    )?;
    if given > 0 {
        w.execute(
            sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
            &[&photo, &keyword],
        )?;
        super::sidecar::enqueue_if_auto(w, &[photo], SidecarFields::KEYWORDS)?;
    }
    Ok(given > 0)
}

/// A face's id, person, state, group and suggested name, as [`PeopleRows`] keeps it.
type FaceRow = (i64, Option<i64>, String, Option<i64>, Option<String>);

/// What a change of faces and people was before and after, for Undo and Redo
/// ([`Catalog::restore_people`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PeopleChange {
    pub before: PeopleRows,
    pub after: PeopleRows,
}

impl PeopleChange {
    /// The change from `before` to `after`, each side told the other's rejections, so
    /// that putting either back changes only the rejections the change made or took
    /// away ([`PeopleRows::others`]).
    fn of(mut before: PeopleRows, mut after: PeopleRows) -> Self {
        before.others = after.rejections.clone();
        after.others = before.rejections.clone();
        Self { before, after }
    }
}

/// Faces, people, rejections and person keywords on photos as they were: of the
/// faces and people a change touched (those absent too), and of their photos and
/// keywords. Taken with the same reach before and after a change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleRows {
    scope: Scope,
    faces: Vec<FaceRow>,
    people: Vec<(i64, i64, Option<i64>, bool)>,
    rejections: Vec<(i64, i64)>,
    /// The rejections the change's other side holds. Putting these rows back takes
    /// away only those of `others` they don't hold, and puts back only those of
    /// `rejections` it doesn't: a rejection the change left alone stays as it is now,
    /// one a rescan carried to a face found again since included.
    others: Vec<(i64, i64)>,
    tagged: Vec<(PhotoId, i64)>,
    /// Which of `tagged` naming gave (`face_keywords`).
    given: Vec<(PhotoId, i64)>,
    /// How many times all face data had been deleted when the rows were taken
    /// ([`FACE_DATA_DELETIONS`]).
    deletions: i64,
}

impl PeopleRows {
    /// The photos whose person keywords the rows hold.
    pub fn photos(&self) -> &[PhotoId] {
        &self.scope.photos
    }
    /// The faces the rows reach, there or not.
    pub fn face_ids(&self) -> impl Iterator<Item = FaceId> + '_ {
        self.scope.faces.iter().map(|f| FaceId(*f))
    }
    /// The rejections the rows hold.
    pub fn rejections(&self) -> impl Iterator<Item = (FaceId, PersonId)> + '_ {
        self.rejections
            .iter()
            .map(|(f, p)| (FaceId(*f), PersonId(*p)))
    }
    /// Leaves photo `id` out, once it is no longer in the catalog.
    pub fn forget_photo(&mut self, id: PhotoId) {
        self.scope.photos.retain(|p| *p != id);
        self.scope.face_photos.retain(|(_, p)| *p != id);
        self.tagged.retain(|(p, _)| *p != id);
        self.given.retain(|(p, _)| *p != id);
    }
}

/// The reach of a change: its faces and people, their faces' photos and the
/// people's keywords.
#[derive(Clone, Debug, Default, PartialEq)]
struct Scope {
    faces: Vec<i64>,
    /// The photo each face was on.
    face_photos: Vec<(i64, PhotoId)>,
    people: Vec<i64>,
    photos: Vec<PhotoId>,
    keywords: Vec<i64>,
}

/// The reach of a change of `faces` and `people`: with the people the faces are now
/// and the keywords `keywords` too.
fn scope_of(
    db: &impl Reads,
    faces: &[FaceId],
    people: &[PersonId],
    keywords: &[i64],
) -> Result<Scope> {
    let mut photos = BTreeSet::new();
    let mut persons: BTreeSet<i64> = people.iter().map(|p| p.0).collect();
    let mut ids = BTreeSet::new();
    let mut face_photos = Vec::new();
    for face in faces {
        if let Some(was) = face_row(db, *face)? {
            photos.insert(was.photo);
            face_photos.push((face.0, was.photo));
            persons.extend(was.person.map(|p| p.0));
            ids.insert(face.0);
        }
    }
    let mut words: BTreeSet<i64> = keywords.iter().copied().collect();
    for person in &persons {
        let keyword: Option<i64> =
            db.read_optional(sql!("SELECT keyword FROM people WHERE id=?"), &[person])?;
        words.extend(keyword);
    }
    face_photos.sort_unstable();
    Ok(Scope {
        faces: ids.into_iter().collect(),
        face_photos,
        people: persons.into_iter().collect(),
        photos: photos.into_iter().collect(),
        keywords: words.into_iter().collect(),
    })
}

/// The rows `scope` reaches, as they are now.
fn snapshot(db: &impl Reads, scope: &Scope) -> Result<PeopleRows> {
    row! {
        struct Face {
            id: i64,
            person: Option<i64>,
            state: String,
            cluster: Option<i64>,
            name: Option<String>,
        }
    }
    row! {
        struct Person {
            id: i64,
            keyword: i64,
            cover: Option<i64>,
            hidden: bool,
        }
    }
    let mut rows = PeopleRows {
        scope: scope.clone(),
        deletions: face_data_deletions(db)?,
        ..Default::default()
    };
    for face in &scope.faces {
        let f: Option<Face> = db.read_optional(
            sql!("SELECT id, person, state, cluster, name FROM faces WHERE id=?"),
            &[face],
        )?;
        rows.faces
            .extend(f.map(|f| (f.id, f.person, f.state, f.cluster, f.name)));
        let rejected: Vec<i64> = db.read(
            sql!("SELECT person FROM face_rejections WHERE face=? ORDER BY person"),
            &[face],
        )?;
        rows.rejections
            .extend(rejected.into_iter().map(|p| (*face, p)));
    }
    for person in &scope.people {
        let p: Option<Person> = db.read_optional(
            sql!("SELECT id, keyword, cover_face, hidden FROM people WHERE id=?"),
            &[person],
        )?;
        rows.people
            .extend(p.map(|p| (p.id, p.keyword, p.cover, p.hidden)));
        let rejected: Vec<i64> = db.read(
            sql!("SELECT face FROM face_rejections WHERE person=? ORDER BY face"),
            &[person],
        )?;
        rows.rejections
            .extend(rejected.into_iter().map(|f| (f, *person)));
    }
    rows.rejections.sort_unstable();
    rows.rejections.dedup();
    for photo in &scope.photos {
        for keyword in &scope.keywords {
            let has: Option<i64> = db.read_optional(
                sql!("SELECT keyword FROM photo_keywords WHERE photo=? AND keyword=?"),
                &[photo, keyword],
            )?;
            if has.is_some() {
                rows.tagged.push((*photo, *keyword));
            }
            let given: Option<i64> = db.read_optional(
                sql!("SELECT keyword FROM face_keywords WHERE photo=? AND keyword=?"),
                &[photo, keyword],
            )?;
            if given.is_some() {
                rows.given.push((*photo, *keyword));
            }
        }
    }
    Ok(rows)
}

/// What [`Catalog::restore_people`] changed beyond the rows it put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// The photos whose person keywords it may have changed: those of the rows, and
    /// the masters Set Copy as Master moved their faces to since.
    pub photos: Vec<PhotoId>,
    /// A person put back took over someone named by their keyword since: faces and
    /// rejections outside the rows became theirs, so whatever holds every face
    /// (grouping) is to read them all again.
    pub took_over: bool,
}

/// Whether finding people is on, as `db` says now ([`Catalog::finds_people`]).
fn finds_people(db: &impl Reads) -> Result<bool> {
    let on: Option<String> =
        db.read_optional(sql!("SELECT value FROM meta WHERE key=?"), &[&FIND_PEOPLE])?;
    Ok(on.as_deref() == Some("1"))
}

/// Why [`Catalog::restore_people`] refused rows: all face data was deleted after they
/// were taken, so they can never be put back, and Undo lets go of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceDataDeleted;

impl std::fmt::Display for FaceDataDeleted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("all face data was deleted since")
    }
}

impl std::error::Error for FaceDataDeleted {}

/// Why [`Catalog::name_faces`] named nobody: every face it was given was replaced by a
/// rescan, or deleted, meanwhile.
#[derive(Debug)]
pub struct FacesChanged;

impl std::fmt::Display for FacesChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the faces changed meanwhile")
    }
}

impl std::error::Error for FacesChanged {}

/// How many times all face data was deleted ([`FACE_DATA_DELETIONS`]).
pub(super) fn face_data_deletions(db: &impl Reads) -> Result<i64> {
    let count: Option<String> = db.read_optional(
        sql!("SELECT value FROM meta WHERE key=?"),
        &[&FACE_DATA_DELETIONS],
    )?;
    Ok(count.and_then(|c| c.parse().ok()).unwrap_or(0))
}

/// Writes `rows` over what their reach holds now. Rows taken before all face data was
/// deleted since (in another window, say) are refused: they would put people back
/// without their faces.
fn put(w: &mut Write<'_>, rows: &PeopleRows) -> Result<Restored> {
    if face_data_deletions(w)? != rows.deletions {
        return Err(FaceDataDeleted.into());
    }
    let scope = &rows.scope;
    // Rejections of the people taken over below, written once the scope's are.
    let mut taken = Vec::new();
    let mut took_over = false;
    for (id, keyword, cover, hidden) in &rows.people {
        // One keyword names one person. Someone named by it since this person went
        // (the name given again, and kept by a face found again outside any change)
        // is this person: this person takes their faces and rejections over.
        let holder: Option<i64> = w.read_optional(
            sql!("SELECT id FROM people WHERE keyword=? AND id<>?"),
            &[keyword, id],
        )?;
        let mut faces: Vec<i64> = Vec::new();
        if let Some(other) = holder {
            took_over = true;
            faces = w.read(sql!("SELECT id FROM faces WHERE person=?"), &[&other])?;
            let rejected: Vec<i64> = w.read(
                sql!("SELECT face FROM face_rejections WHERE person=?"),
                &[&other],
            )?;
            taken.extend(rejected.into_iter().map(|face| (face, *id)));
            w.execute(
                sql!("UPDATE faces SET person=NULL WHERE person=?"),
                &[&other],
            )?;
            w.execute(sql!("DELETE FROM people WHERE id=?"), &[&other])?;
        }
        w.execute(
            sql!(
                "INSERT INTO people(id, keyword, cover_face, hidden) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET keyword=?2, cover_face=?3, hidden=?4"
            ),
            &[id, keyword, cover, hidden],
        )?;
        for face in &faces {
            w.execute(sql!("UPDATE faces SET person=? WHERE id=?"), &[id, face])?;
        }
        raise_id(w, Ids::People, *id)?;
        mark_person_keyword(w, *keyword)?;
    }
    for (id, person, state, cluster, name) in &rows.faces {
        w.execute(
            sql!("UPDATE faces SET person=?, state=?, cluster=?, name=? WHERE id=?"),
            &[person, state, cluster, name, id],
        )?;
    }
    for person in &scope.people {
        if !rows.people.iter().any(|p| p.0 == *person) {
            // A person named in faces the change didn't touch (a face found again
            // since took its name) stays.
            let named: i64 = w.read_one(
                sql!("SELECT count(*) FROM faces WHERE person=? AND state='confirmed'"),
                &[person],
            )?;
            if named > 0 {
                continue;
            }
            w.execute(
                sql!("UPDATE faces SET person=NULL, state='unnamed' WHERE person=?"),
                &[person],
            )?;
            w.execute(sql!("DELETE FROM people WHERE id=?"), &[person])?;
        }
    }
    // Keywords are put back only on photos where a face the change touched still is:
    // on one whose faces were all found again since, they follow those faces. A face
    // Set Copy as Master moved since is on its new master, which gets or loses the
    // keywords as naming would give or take them there.
    let mut photos = Vec::new();
    let mut moved = BTreeSet::new();
    for photo in &scope.photos {
        let mine: Vec<i64> = scope
            .face_photos
            .iter()
            .filter(|(_, p)| p == photo)
            .map(|(f, _)| *f)
            .collect();
        let mut here = mine.is_empty();
        for face in &mine {
            let now: Option<PhotoId> =
                w.read_optional(sql!("SELECT photo FROM faces WHERE id=?"), &[face])?;
            here |= now == Some(*photo);
            moved.extend(now.filter(|now| now != photo));
        }
        if here {
            photos.push(*photo);
        }
    }
    // A virtual copy has no faces of its own: it is in reach through its master's, so
    // it follows its master where the master's were found again since.
    let mut skipped = Vec::new();
    for photo in &photos {
        let master: Option<PhotoId> = w.read_optional(
            sql!("SELECT master_id FROM photos WHERE id=? AND master_id IS NOT NULL"),
            &[photo],
        )?;
        if master.is_some_and(|m| scope.photos.contains(&m) && !photos.contains(&m)) {
            skipped.push(*photo);
        }
    }
    photos.retain(|p| !skipped.contains(p));
    // Only the rejections the change made or took away ([`PeopleRows::others`]).
    for (face, person) in rows.others.iter().filter(|r| !rows.rejections.contains(r)) {
        w.execute(
            sql!("DELETE FROM face_rejections WHERE face=? AND person=?"),
            &[face, person],
        )?;
    }
    let changed = rows.rejections.iter().filter(|r| !rows.others.contains(r));
    for (face, person) in changed.chain(&taken) {
        w.execute(
            sql!(
                "INSERT INTO face_rejections(face, person)
                 SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM faces WHERE id=?1)
                 AND EXISTS (SELECT 1 FROM people WHERE id=?2)
                 ON CONFLICT DO NOTHING"
            ),
            &[face, person],
        )?;
    }
    // A face now theirs is not rejected for them.
    for (_, person) in &taken {
        w.execute(
            sql!(
                "DELETE FROM face_rejections WHERE person=? AND face IN
                 (SELECT id FROM faces WHERE person=? AND state='confirmed')"
            ),
            &[person, person],
        )?;
    }
    let mut had = Vec::new();
    let mut given_before = BTreeSet::new();
    for photo in &photos {
        had.push((*photo, keyword_ids(w, *photo)?));
        for keyword in &scope.keywords {
            let given: Option<i64> = w.read_optional(
                sql!("SELECT 1 FROM face_keywords WHERE photo=? AND keyword=?"),
                &[photo, keyword],
            )?;
            if given.is_some() {
                given_before.insert((*photo, *keyword));
            }
        }
        for keyword in &scope.keywords {
            w.execute(
                sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                &[photo, keyword],
            )?;
            w.execute(
                sql!("DELETE FROM face_keywords WHERE photo=? AND keyword=?"),
                &[photo, keyword],
            )?;
        }
    }
    for (photo, keyword) in rows.given.iter().filter(|(p, _)| photos.contains(p)) {
        w.execute(
            sql!(
                "INSERT INTO face_keywords(photo, keyword)
                 SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos WHERE id=?1)
                 AND EXISTS (SELECT 1 FROM keywords WHERE id=?2)
                 ON CONFLICT DO NOTHING"
            ),
            &[photo, keyword],
        )?;
    }
    for (photo, keyword) in rows.tagged.iter().filter(|(p, _)| photos.contains(p)) {
        w.execute(
            sql!(
                "INSERT INTO photo_keywords(photo, keyword)
                 SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos WHERE id=?1)
                 AND EXISTS (SELECT 1 FROM keywords WHERE id=?2)
                 ON CONFLICT DO NOTHING"
            ),
            &[photo, keyword],
        )?;
    }
    // A keyword the photo has by hand stays: Undo takes away only what naming gave
    // (`face_keywords`). One naming gave stays too while a face of the same person is
    // confirmed on the photo outside this change (in another window, say). One the
    // photo no longer had (taken off by hand) is not put back. The sidecar is queued
    // below, only where the keywords changed.
    for (photo, had) in &had {
        for keyword in scope.keywords.iter().filter(|k| had.contains(k)) {
            let given = given_before.contains(&(*photo, *keyword));
            if given && !confirmed_on(w, *photo, *keyword)? {
                continue;
            }
            w.execute(
                sql!(
                    "INSERT INTO photo_keywords(photo, keyword) VALUES (?, ?)
                     ON CONFLICT DO NOTHING"
                ),
                &[photo, keyword],
            )?;
            if given {
                w.execute(
                    sql!(
                        "INSERT INTO face_keywords(photo, keyword) VALUES (?, ?)
                         ON CONFLICT DO NOTHING"
                    ),
                    &[photo, keyword],
                )?;
            }
        }
    }
    // Only where keywords changed: a write for nothing would make a sidecar where there
    // is none, or put back keywords another application changed in one.
    let mut changed = Vec::new();
    for (photo, had) in had {
        if keyword_ids(w, photo)? != had {
            changed.push(photo);
        }
    }
    super::sidecar::enqueue_if_auto(w, &changed, SidecarFields::KEYWORDS)?;
    for photo in moved.iter().filter(|p| !photos.contains(p)) {
        for keyword in &scope.keywords {
            if confirmed_on(w, *photo, *keyword)? {
                tag(w, &[*photo], *keyword)?;
            } else {
                untag(w, *photo, *keyword)?;
            }
        }
    }
    photos.extend(moved);
    photos.sort_unstable();
    photos.dedup();
    Ok(Restored { photos, took_over })
}

/// Whether a face on `photo` is confirmed as the person `keyword` names, while that
/// keyword is there to give.
fn confirmed_on(w: &Write<'_>, photo: PhotoId, keyword: i64) -> Result<bool> {
    let named: i64 = w.read_one(
        sql!(
            "SELECT count(*) FROM faces f JOIN people p ON p.id = f.person
             JOIN keywords k ON k.id = p.keyword
             WHERE f.photo=? AND f.state='confirmed' AND p.keyword=?"
        ),
        &[&photo, &keyword],
    )?;
    Ok(named > 0)
}

/// The keywords `photo` has.
fn keyword_ids(w: &Write<'_>, photo: PhotoId) -> Result<BTreeSet<i64>> {
    Ok(w.read::<i64>(
        sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
        &[&photo],
    )?
    .into_iter()
    .collect())
}

/// Runs `change` on `faces` and `people` with their rows taken before and after it.
fn changing(
    w: &mut Write<'_>,
    faces: &[FaceId],
    people: &[PersonId],
    change: impl FnOnce(&mut Write<'_>) -> Result<()>,
) -> Result<PeopleChange> {
    let scope = scope_of(w, faces, people, &[])?;
    let before = snapshot(w, &scope)?;
    change(w)?;
    Ok(PeopleChange::of(before, snapshot(w, &scope)?))
}

/// Reads what grouping starts from on a connection of its own, so a thread other than
/// the one holding the catalog reads every face's vector.
#[derive(Clone, Debug)]
pub struct FaceReader {
    location: super::CatalogLocation,
}

/// Every face of one model and the rejections: what grouping starts from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupingInput {
    pub faces: Vec<StoredFace>,
    pub rejections: Vec<(FaceId, PersonId)>,
}

impl FaceReader {
    /// Reads `model`'s faces and the rejections, in one read
    /// transaction.
    pub fn read(&self, model: &str) -> Result<GroupingInput> {
        let db = super::db::Db::open_read_only(&self.location)?;
        db.snapshot(|r| {
            let mut faces = read_faces(
                r,
                sql!(
                    "SELECT id, photo, model, x, y, w, h, score, pixels, landmarks, embedding,
                         person, state, cluster
                     FROM faces WHERE model=? ORDER BY id"
                ),
                &[&model],
            )?;
            unname_people_gone(r, &mut faces)?;
            row! {
                struct Rejection {
                    face: i64,
                    person: i64,
                }
            }
            let rejections: Vec<Rejection> = r.read(
                sql!("SELECT face, person FROM face_rejections ORDER BY face, person"),
                &[],
            )?;
            Ok(GroupingInput {
                faces,
                rejections: rejections
                    .into_iter()
                    .map(|j| (FaceId(j.face), PersonId(j.person)))
                    .collect(),
            })
        })
    }
}

impl Catalog {
    /// A reader of what grouping starts from, for another thread.
    pub fn face_reader(&self) -> FaceReader {
        FaceReader {
            location: self.location.clone(),
        }
    }
}

/// Person `person`'s keyword; an error when the person or their keyword is gone.
fn keyword_of(db: &impl Reads, person: PersonId) -> Result<i64> {
    let keyword: Option<i64> = db.read_optional(
        sql!(
            "SELECT p.keyword FROM people p JOIN keywords k ON k.id = p.keyword
             WHERE p.id=?"
        ),
        &[&person.0],
    )?;
    keyword.context("That person is no longer in the catalog")
}

/// A face's photo, person and state; `None` when it is gone.
struct Was {
    photo: PhotoId,
    person: Option<PersonId>,
    state: FaceState,
}

fn face_row(db: &impl Reads, face: FaceId) -> Result<Option<Was>> {
    row! {
        struct Row {
            photo: PhotoId,
            person: Option<i64>,
            state: String,
        }
    }
    let row: Option<Row> = db.read_optional(
        sql!("SELECT photo, person, state FROM faces WHERE id=?"),
        &[&face.0],
    )?;
    row.map(|r| {
        Ok(Was {
            photo: r.photo,
            person: r.person.map(PersonId),
            state: FaceState::parse(&r.state).context("A face's state is not one this knows")?,
        })
    })
    .transpose()
}

/// Makes face `face`, which `was` describes, nobody's; its photo loses a confirmed
/// person's keyword when no other face in it is theirs.
fn unname(w: &mut Write<'_>, face: FaceId, was: &Was) -> Result<()> {
    // The user decided: a name a region suggested is no longer suggested. A confirmed
    // face's group is one it was given while its person's keyword was deleted
    // (`save_face_grouping`), not one grouping has for it now.
    w.execute(
        sql!(
            "UPDATE faces SET person=NULL, state='unnamed',
                 name=CASE WHEN name IS NULL THEN NULL ELSE '' END,
                 cluster=CASE WHEN state='confirmed' THEN NULL ELSE cluster END
             WHERE id=?"
        ),
        &[&face.0],
    )?;
    if let (FaceState::Confirmed, Some(person)) = (was.state, was.person) {
        let others: i64 = w.read_one(
            sql!(
                "SELECT count(*) FROM faces WHERE photo=? AND person=? AND state='confirmed'
                 AND model <> 'mwg-rs'"
            ),
            &[&was.photo, &person.0],
        )?;
        let keyword: Option<i64> =
            w.read_optional(sql!("SELECT keyword FROM people WHERE id=?"), &[&person.0])?;
        if let (0, Some(keyword)) = (others, keyword) {
            untag(w, was.photo, keyword)?;
        }
    }
    Ok(())
}

/// [`Catalog::save_face_scans`] for one scan.
fn save_scan(w: &mut Write<'_>, scan: &FaceScan, saved: &mut SavedScans) -> Result<()> {
    let master: Option<Option<PhotoId>> = w.read_optional(
        sql!("SELECT master_id FROM photos WHERE id=?"),
        &[&scan.photo],
    )?;
    let Some(master) = master else {
        return Ok(());
    };
    let photo = master.unwrap_or(scan.photo);
    let identity = serde_json::to_string(&scan.identity)?;
    let recorded: Option<String> = w.read_optional(
        sql!("SELECT identity FROM face_scans WHERE photo=? AND model=?"),
        &[&photo, &scan.model],
    )?;
    let recorded = recorded.and_then(|r| serde_json::from_str::<Identity>(&r).ok());
    if recorded.as_ref() == Some(&scan.identity) {
        return Ok(());
    }
    // The scan recorded is of the version the file's checksum was last read from: a
    // scan of another version is older (saved late, by another window say), as a
    // file is scanned again only once its checksum says it changed.
    let checked: Option<String> = w.read_optional(
        sql!("SELECT identity FROM photo_checksums WHERE photo=?"),
        &[&photo],
    )?;
    let checked = checked.and_then(|c| serde_json::from_str::<Identity>(&c).ok());
    if recorded.is_some() && recorded == checked {
        return Ok(());
    }
    row! {
        struct Old {
            id: i64,
            x: f64,
            y: f64,
            w: f64,
            h: f64,
            person: Option<i64>,
            state: String,
            name: Option<String>,
        }
    }
    let old: Vec<Old> = w.read(
        sql!(
            "SELECT id, x, y, w, h, person, state, name FROM faces
             WHERE photo=? AND model=? ORDER BY id"
        ),
        &[&photo, &scan.model],
    )?;
    // Face regions read from the file's XMP, in the frame as stored, turned upright
    // as the scan's image was.
    row! {
        struct Hint {
            x: f64,
            y: f64,
            w: f64,
            h: f64,
            name: String,
        }
    }
    let hints: Vec<Hint> = w.read(
        sql!(
            "SELECT x, y, w, h, name FROM faces
             WHERE photo=? AND model = 'mwg-rs'
             AND name IS NOT NULL AND name<>'' ORDER BY id"
        ),
        &[&photo],
    )?;
    // Only on files stored upright, mirrored or upside down: the frame regions are in
    // on a file turned a quarter (orientations 5 to 8) isn't measured on real files
    // yet, and a region read in the wrong frame could name a stranger; nor where the
    // orientation the preview was turned by isn't known.
    let hints: Vec<([f64; 4], String)> = match scan.orientation.filter(|o| (1..=4).contains(o)) {
        None => Vec::new(),
        Some(orientation) => hints
            .into_iter()
            .map(|h| {
                let centre = [h.x + h.w / 2., h.y + h.h / 2., h.w, h.h].map(|v| v as f32);
                let [x, y, w, h2] =
                    crate::xmp::regions::to_upright(orientation, centre).map(f64::from);
                ([x - w / 2., y - h2 / 2., w, h2], h.name)
            })
            .collect(),
    };
    // Which old face each one found is: the most overlapping not yet taken, in the
    // detector's order.
    let mut taken = BTreeSet::new();
    let mut sames: Vec<Option<&Old>> = Vec::with_capacity(scan.faces.len());
    for face in &scan.faces {
        let bbox = face.bbox.map(f64::from);
        let same = old
            .iter()
            .filter(|o| !taken.contains(&o.id))
            .map(|o| (iou(bbox, [o.x, o.y, o.w, o.h]), o))
            .filter(|(overlap, _)| *overlap >= f64::from(SAME_FACE))
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.id.cmp(&a.1.id)))
            .map(|(_, o)| o);
        if let Some(o) = same {
            taken.insert(o.id);
        }
        sames.push(same);
    }
    // The names regions other applications named suggest, for the user to confirm.
    // A face seen before keeps what it had, a decision included, and a region whose
    // name such a face has or is confirmed as names no other. The others go to the
    // faces they overlap most, all pairs together (regions are drawn around faces less
    // tightly than the detector's boxes), never with a name the face was rejected for.
    let mut names: Vec<Option<String>> = vec![None; scan.faces.len()];
    let mut used = vec![false; hints.len()];
    let mut pairs = Vec::new();
    for (n, (face, same)) in scan.faces.iter().zip(&sames).enumerate() {
        // A decision ('') is kept; a suggestion is worked out again from the regions
        // there now.
        if let Some(o) = same
            && (o.name.as_deref() == Some("") || o.state == "confirmed")
        {
            names[n] = o.name.clone();
            let mut keys: Vec<String> = o.name.iter().filter(|n| !n.is_empty()).cloned().collect();
            if let Some(person) = o.person.filter(|_| o.state == "confirmed") {
                let name: Option<String> = w.read_optional(
                    sql!(
                        "SELECT k.name FROM people p JOIN keywords k ON k.id = p.keyword
                         WHERE p.id=?"
                    ),
                    &[&person],
                )?;
                keys.extend(name);
            }
            for key in keys.iter().map(|n| crate::metadata::keyword_key(n)) {
                for (i, (_, hint)) in hints.iter().enumerate() {
                    if crate::metadata::keyword_key(hint) == key {
                        used[i] = true;
                    }
                }
            }
            continue;
        }
        let rejected: Vec<String> = match same {
            Some(o) => w.read(
                sql!(
                    "SELECT k.name FROM face_rejections r JOIN people p ON p.id = r.person
                     JOIN keywords k ON k.id = p.keyword WHERE r.face=? ORDER BY k.id"
                ),
                &[&o.id],
            )?,
            None => Vec::new(),
        };
        let rejected: BTreeSet<String> = rejected
            .iter()
            .map(|n| crate::metadata::keyword_key(n))
            .collect();
        let bbox = face.bbox.map(f64::from);
        for (i, (area, name)) in hints.iter().enumerate() {
            let overlap = iou(bbox, *area);
            if overlap >= REGION_FACE && !rejected.contains(&crate::metadata::keyword_key(name)) {
                pairs.push((overlap, n, i));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    // A name goes to one face: regions of one name (written twice, or by a master
    // and its virtual copy) are used up together.
    for (_, n, i) in pairs {
        if names[n].is_none() && !used[i] {
            let key = crate::metadata::keyword_key(&hints[i].1);
            for (j, (_, other)) in hints.iter().enumerate() {
                if crate::metadata::keyword_key(other) == key {
                    used[j] = true;
                }
            }
            names[n] = Some(hints[i].1.clone());
        }
    }
    for ((face, same), name) in scan.faces.iter().zip(&sames).zip(names) {
        let (person, state) = match same {
            Some(o) if o.state == "confirmed" => (o.person, "confirmed"),
            _ => (None, "unnamed"),
        };
        let id = next_id(w, Ids::Faces)?;
        w.execute(
            sql!(
                "INSERT INTO faces(id, photo, model, x, y, w, h, score, pixels, landmarks,
                     embedding, person, state, name)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ),
            &[
                &id,
                &photo,
                &scan.model,
                &f64::from(face.bbox[0]),
                &f64::from(face.bbox[1]),
                &f64::from(face.bbox[2]),
                &f64::from(face.bbox[3]),
                &f64::from(face.score),
                &f64::from(face.pixels),
                &floats(face.landmarks.iter().flatten().copied()),
                &floats(face.embedding.iter().copied()),
                &person,
                &state,
                &name,
            ],
        )?;
        if let Some(o) = same {
            w.execute(
                sql!(
                    "INSERT INTO face_rejections(face, person)
                     SELECT ?, person FROM face_rejections WHERE face=?"
                ),
                &[&id, &o.id],
            )?;
            let rejected: Vec<i64> = w.read(
                sql!("SELECT person FROM face_rejections WHERE face=? ORDER BY person"),
                &[&id],
            )?;
            saved
                .rejected
                .extend(rejected.into_iter().map(|p| (FaceId(id), PersonId(p))));
            w.execute(
                sql!("UPDATE people SET cover_face=? WHERE cover_face=?"),
                &[&id, &o.id],
            )?;
        }
        saved.added.push(FaceId(id));
    }
    for o in &old {
        w.execute(sql!("DELETE FROM faces WHERE id=?"), &[&o.id])?;
        saved.removed.push(FaceId(o.id));
    }
    // A person whose last confirmed face here was not found again loses the keyword
    // naming gave the photo, as unnaming the face would take it; one the user gave by
    // hand stays ([`untag`]).
    let lost: BTreeSet<i64> = old
        .iter()
        .filter(|o| o.state == "confirmed")
        .filter_map(|o| o.person)
        .collect();
    for person in lost {
        let keyword: Option<i64> =
            w.read_optional(sql!("SELECT keyword FROM people WHERE id=?"), &[&person])?;
        let Some(keyword) = keyword else {
            continue;
        };
        if !confirmed_on(w, photo, keyword)? && untag(w, photo, keyword)? {
            saved.untagged.push(photo);
        }
    }
    w.execute(
        sql!(
            "INSERT INTO face_scans(photo, model, identity, width, height) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(photo, model) DO UPDATE SET identity=excluded.identity,
                 width=excluded.width, height=excluded.height"
        ),
        &[&photo, &scan.model, &identity, &scan.size.0, &scan.size.1],
    )?;
    Ok(())
}

/// The faces' and the people's ids, each never given again, as keywords' are: so a
/// grouping worked out before a face or a person was deleted can't land on one made
/// since.
#[derive(Clone, Copy)]
pub(super) enum Ids {
    Faces,
    People,
}

/// The highest id of `ids` given: its counter's, else, where none was given yet, its
/// table's highest.
pub(super) fn highest_id(w: &Write<'_>, ids: Ids) -> Result<i64> {
    let (counter, highest): (Option<i64>, Option<i64>) = match ids {
        Ids::Faces => (
            w.read_optional(
                sql!("SELECT value FROM catalog_counters WHERE name='face_id'"),
                &[],
            )?,
            w.read_one(sql!("SELECT max(id) FROM faces"), &[])?,
        ),
        Ids::People => (
            w.read_optional(
                sql!("SELECT value FROM catalog_counters WHERE name='person_id'"),
                &[],
            )?,
            w.read_one(sql!("SELECT max(id) FROM people"), &[])?,
        ),
    };
    Ok(counter.unwrap_or(0).max(highest.unwrap_or(0)))
}

/// Records `id` as the highest of `ids` given.
pub(super) fn raise_id(w: &mut Write<'_>, ids: Ids, id: i64) -> Result<()> {
    let name = match ids {
        Ids::Faces => "face_id",
        Ids::People => "person_id",
    };
    w.execute(
        sql!(
            "INSERT INTO catalog_counters(name, value) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET value=excluded.value
             WHERE excluded.value > catalog_counters.value"
        ),
        &[&name, &id],
    )?;
    Ok(())
}

/// A new id of `ids`, recorded as given.
fn next_id(w: &mut Write<'_>, ids: Ids) -> Result<i64> {
    let id = highest_id(w, ids)? + 1;
    raise_id(w, ids, id)?;
    Ok(id)
}

/// The scans of master `photo` that read the file `was`, now found to be `now` with
/// the same bytes (checked by its checksum): kept as scans of `now`, so the file isn't
/// scanned again. A scan of another version is left to be scanned again.
pub(super) fn follow_file(
    w: &mut Write<'_>,
    photo: PhotoId,
    was: &Identity,
    now: &Identity,
) -> Result<()> {
    row! {
        struct Scan {
            model: String,
            identity: String,
        }
    }
    let scans: Vec<Scan> = w.read(
        sql!("SELECT model, identity FROM face_scans WHERE photo=?"),
        &[&photo],
    )?;
    let now = serde_json::to_string(now)?;
    for scan in scans {
        if serde_json::from_str::<Identity>(&scan.identity)
            .ok()
            .as_ref()
            == Some(was)
        {
            w.execute(
                sql!("UPDATE face_scans SET identity=? WHERE photo=? AND model=?"),
                &[&now, &photo, &scan.model],
            )?;
        }
    }
    Ok(())
}

/// Records the face regions read from a file (`model`), for photo `photo`'s master, in
/// the frame as stored: with `overwrite` in place of those it had, else only where it
/// had none. A region is kept with its name alone: it names nobody until the user
/// confirms the name it suggests for a face a scan finds there, so nothing is made
/// while finding people is off. Regions without a name are left out.
pub(super) fn import_regions(
    w: &mut Write<'_>,
    photo: PhotoId,
    model: &str,
    regions: &[crate::xmp::regions::Region],
    overwrite: bool,
) -> Result<()> {
    let master: Option<Option<PhotoId>> =
        w.read_optional(sql!("SELECT master_id FROM photos WHERE id=?"), &[&photo])?;
    let Some(master) = master else {
        return Ok(());
    };
    let photo = master.unwrap_or(photo);
    let had: i64 = w.read_one(
        sql!("SELECT count(*) FROM faces WHERE photo=? AND model=?"),
        &[&photo, &model],
    )?;
    if had > 0 && !overwrite {
        return Ok(());
    }
    w.execute(
        sql!("DELETE FROM faces WHERE photo=? AND model=?"),
        &[&photo, &model],
    )?;
    for region in regions {
        let [x, y, rw, rh] = region.area;
        let name = crate::metadata::keyword_name(&region.name);
        if name.is_empty() {
            continue;
        }
        insert_hint(
            w,
            photo,
            model,
            [x - rw / 2., y - rh / 2., rw, rh].map(f64::from),
            &name,
        )?;
    }
    Ok(())
}

/// A face region another application named, kept as [`import_regions`] keeps it.
fn insert_hint(
    w: &mut Write<'_>,
    photo: PhotoId,
    model: &str,
    [x, y, rw, rh]: [f64; 4],
    name: &str,
) -> Result<()> {
    let id = next_id(w, Ids::Faces)?;
    w.execute(
        sql!(
            "INSERT INTO faces(id, photo, model, x, y, w, h, score, pixels, landmarks,
                 embedding, person, state, name)
             VALUES (?, ?, ?, ?, ?, ?, ?, 1, 0, ?, ?, NULL, 'unnamed', ?)"
        ),
        &[
            &id,
            &photo,
            &model,
            &x,
            &y,
            &rw,
            &rh,
            &floats([0.0f32; 10].into_iter()),
            &floats(std::iter::empty()),
            &name,
        ],
    )?;
    Ok(())
}

/// The keywords named `name` (ignoring case) that photo `photo` has and that may be a
/// person's, best first: one a person is named by already, then those under *People*,
/// then top-level ones (the flat person keywords Lightroom writes), the lowest id first
/// within each. A keyword of that name elsewhere ("Places › Jordan") is a place or a
/// thing, never taken.
fn photo_person_keywords(w: &Write<'_>, photo: PhotoId, name: &str) -> Result<Vec<i64>> {
    row! {
        struct Tagged {
            id: i64,
            name: String,
            parent: Option<i64>,
            parent_name: Option<String>,
            person: Option<i64>,
        }
    }
    let key = crate::metadata::keyword_key(name);
    let tagged: Vec<Tagged> = w.read(
        sql!(
            "SELECT k.id, k.name, k.parent, pk.name,
                 (SELECT pe.id FROM people pe WHERE pe.keyword = k.id)
             FROM photo_keywords t JOIN keywords k ON k.id = t.keyword
             LEFT JOIN keywords pk ON pk.id = k.parent
             WHERE t.photo=? ORDER BY k.id"
        ),
        &[&photo],
    )?;
    let mut found: Vec<(u8, i64)> = Vec::new();
    for k in tagged
        .iter()
        .filter(|k| crate::metadata::keyword_key(&k.name) == key)
    {
        let under_people = k.parent_name.as_deref().is_some_and(|n| {
            crate::metadata::keyword_key(n) == crate::metadata::keyword_key(PEOPLE_KEYWORD)
        }) && top_level(w, k.parent)?;
        let rank = if k.person.is_some() {
            0
        } else if under_people {
            1
        } else if top_level(w, Some(k.id))? {
            2
        } else {
            continue;
        };
        found.push((rank, k.id));
    }
    found.sort_unstable();
    Ok(found.into_iter().map(|(_, id)| id).collect())
}

/// Whether keyword `id` is at the top of the list: no parent, or Lightroom's hidden
/// root as its parent.
fn top_level(w: &Write<'_>, id: Option<i64>) -> Result<bool> {
    row! {
        struct Parent {
            parent: Option<i64>,
            name: Option<String>,
            grand: Option<i64>,
        }
    }
    let Some(id) = id else {
        return Ok(false);
    };
    let row: Option<Parent> = w.read_optional(
        sql!(
            "SELECT k.parent, p.name, p.parent FROM keywords k
             LEFT JOIN keywords p ON p.id = k.parent WHERE k.id=?"
        ),
        &[&id],
    )?;
    Ok(row.is_some_and(|r| {
        r.parent.is_none()
            || r.name
                .as_deref()
                .is_some_and(|n| super::keywords::is_root(n, r.grand))
    }))
}

/// Two boxes' shared area over the area they cover.
fn iou(a: [f64; 4], b: [f64; 4]) -> f64 {
    let w = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.0);
    let h = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - w * h;
    if union > 0.0 { w * h / union } else { 0.0 }
}

/// Numbers stored as little-endian 32-bit floats, one after another.
fn floats(values: impl Iterator<Item = f32>) -> Vec<u8> {
    values.flat_map(f32::to_le_bytes).collect()
}

/// [`floats`] read back; `None` when the bytes aren't a whole number of them.
fn read_floats(bytes: &[u8]) -> Option<Vec<f32>> {
    let (whole, rest) = bytes.as_chunks::<4>();
    rest.is_empty()
        .then(|| whole.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

/// Faces read with `sql`, whose columns are [`StoredFace`]'s. A row this release
/// doesn't understand (a state or a vector it can't read) is left out; a vector that
/// isn't finite is read as none.
fn read_faces(
    db: &impl Reads,
    sql: super::db::Sql,
    params: &[&dyn super::value::ToValue],
) -> Result<Vec<StoredFace>> {
    row! {
        struct Row {
            id: i64,
            photo: PhotoId,
            model: String,
            x: f64,
            y: f64,
            w: f64,
            h: f64,
            score: f64,
            pixels: f64,
            landmarks: Vec<u8>,
            embedding: Vec<u8>,
            person: Option<i64>,
            state: String,
            cluster: Option<i64>,
        }
    }
    let rows: Vec<Row> = db.read(sql, params)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let points = read_floats(&r.landmarks).filter(|p| p.len() == 10)?;
            let mut landmarks = [[0.0f32; 2]; 5];
            for (n, point) in landmarks.iter_mut().enumerate() {
                *point = [points[2 * n], points[2 * n + 1]];
            }
            let mut embedding = read_floats(&r.embedding)?;
            // A vector that isn't finite is none: grouping, which skips faces without
            // one, would otherwise take it as near every face.
            if !embedding.iter().all(|x| x.is_finite()) {
                embedding.clear();
            }
            Some(StoredFace {
                id: FaceId(r.id),
                photo: r.photo,
                model: r.model,
                bbox: [r.x as f32, r.y as f32, r.w as f32, r.h as f32],
                score: r.score as f32,
                pixels: r.pixels as f32,
                landmarks,
                embedding,
                person: r.person.map(PersonId),
                state: FaceState::parse(&r.state)?,
                cluster: r.cluster,
            })
        })
        .collect())
}

/// Reads the faces of a person whose keyword was deleted as nobody's: a name is a
/// keyword, so without it they are unnamed, grouped and named as any face. The rows
/// keep the person, so an Undo of the deletion, which puts the keyword back, brings
/// the person back with their faces. A keyword can also be deleted by a release
/// without people, so the rule is kept on reading rather than when deleting.
fn unname_people_gone(db: &impl Reads, faces: &mut [StoredFace]) -> Result<()> {
    if faces.iter().all(|f| f.person.is_none()) {
        return Ok(());
    }
    let named: BTreeSet<i64> = db
        .read::<i64>(
            sql!("SELECT p.id FROM people p JOIN keywords k ON k.id = p.keyword"),
            &[],
        )?
        .into_iter()
        .collect();
    for face in faces {
        if face.person.is_some_and(|p| !named.contains(&p.0)) {
            face.person = None;
            face.state = FaceState::Unnamed;
        }
    }
    Ok(())
}

/// [`Catalog::person_keywords`], read through `db`.
pub(super) fn person_keywords(db: &impl Reads) -> Result<BTreeSet<i64>> {
    Ok(db
        .read::<i64>(
            sql!("SELECT keyword FROM people UNION SELECT keyword FROM person_keywords"),
            &[],
        )?
        .into_iter()
        .collect())
}

/// [`Catalog::named_faces`], read through `db`.
pub(super) fn named_faces(db: &impl Reads, photo: PhotoId, model: &str) -> Result<NamedFaces> {
    row! {
        struct Row {
            name: String,
            x: f64,
            y: f64,
            w: f64,
            h: f64,
        }
    }
    let rows: Vec<Row> = db.read(
        sql!(
            "SELECT k.name, f.x, f.y, f.w, f.h
             FROM photos p JOIN faces f ON f.photo = COALESCE(p.master_id, p.id)
             JOIN people pe ON pe.id = f.person JOIN keywords k ON k.id = pe.keyword
             JOIN photo_keywords t ON t.photo = p.id AND t.keyword = pe.keyword
             LEFT JOIN keyword_export e ON e.keyword = pe.keyword
             WHERE p.id=? AND f.model=? AND f.state='confirmed'
             AND COALESCE(e.include, 1) <> 0 ORDER BY f.id"
        ),
        &[&photo, &model],
    )?;
    row! {
        struct Size {
            width: Option<u32>,
            height: Option<u32>,
        }
    }
    let size: Option<Size> = db.read_optional(
        sql!(
            "SELECT s.width, s.height FROM photos p
             JOIN face_scans s ON s.photo = COALESCE(p.master_id, p.id)
             WHERE p.id=? AND s.model=?"
        ),
        &[&photo, &model],
    )?;
    Ok(NamedFaces {
        faces: rows
            .into_iter()
            .map(|r| (r.name, [r.x as f32, r.y as f32, r.w as f32, r.h as f32]))
            .collect(),
        found: size.and_then(|s| Some((s.width?, s.height?))),
    })
}
