//! People found in photos (docs/people.md): the faces a scan found in each master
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
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The parent keyword a person's keyword is made under.
pub const PEOPLE_KEYWORD: &str = "People";

/// A face's id: never given again, as `faces` numbers its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceId(pub i64);

/// A person's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PersonId(pub i64);

/// A face a scan found, as the models gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundFace {
    /// Left, top, width and height as fractions of the image's width and height, in its
    /// unrotated frame.
    pub bbox: [f32; 4],
    pub score: f32,
    /// The box's shorter side in the pixels of the image analysed.
    pub pixels: f32,
    /// The five landmarks in the same frame as the box.
    pub landmarks: [[f32; 2]; 5],
    /// The embedder's unit vector.
    pub embedding: Vec<f32>,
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
    /// Their confirmed faces, and the photos those are in.
    pub faces: usize,
    pub photos: usize,
}

/// The faces a write of scans added and took away, for grouping to follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedScans {
    pub added: Vec<FaceId>,
    pub removed: Vec<FaceId>,
}

/// A face's box on a rescan has to overlap the old one by this much (intersection over
/// union) to take over its name and rejections.
const SAME_FACE: f32 = 0.5;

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
    pub fn save_face_scans(&mut self, scans: &[FaceScan]) -> Result<SavedScans> {
        self.db.write(|w| {
            let mut saved = SavedScans::default();
            for scan in scans {
                save_scan(w, scan, &mut saved)?;
            }
            Ok(saved)
        })
    }

    /// Every face `model` found, by id.
    pub fn faces(&self, model: &str) -> Result<Vec<StoredFace>> {
        read_faces(
            &self.db,
            sql!(
                "SELECT id, photo, model, x, y, w, h, score, pixels, landmarks, embedding,
                     person, state, cluster
                 FROM faces WHERE model=? ORDER BY id"
            ),
            &[&model],
        )
    }

    /// The faces found in `photo`'s master, of every model, by id.
    pub fn faces_in(&self, photo: PhotoId) -> Result<Vec<StoredFace>> {
        read_faces(
            &self.db,
            sql!(
                "SELECT f.id, f.photo, f.model, f.x, f.y, f.w, f.h, f.score, f.pixels,
                     f.landmarks, f.embedding, f.person, f.state, f.cluster
                 FROM faces f JOIN photos p ON f.photo = COALESCE(p.master_id, p.id)
                 WHERE p.id=? ORDER BY f.id"
            ),
            &[&photo],
        )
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

    /// Every person whose keyword is in the catalog, by name. One whose keyword was
    /// deleted is left out until an Undo puts it back.
    pub fn people(&self) -> Result<Vec<Person>> {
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
                      AND f.state = 'confirmed'),
                     (SELECT count(DISTINCT f.photo) FROM faces f WHERE f.person = p.id
                      AND f.state = 'confirmed')
                 FROM people p JOIN keywords k ON k.id = p.keyword
                 ORDER BY k.name, p.id"
            ),
            &[],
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
    /// else a new one with the keyword of that name (found at any level, as a typed
    /// keyword is), else with a new keyword *People* › `name`. Naming a group with a
    /// person's name joins it to them.
    pub fn person_named(&mut self, name: &str) -> Result<PersonId> {
        let name = crate::metadata::keyword_name(name);
        super::keywords::check_name(&name)?;
        self.db.write(|w| {
            let all = super::keywords::keyword_list(w)?;
            let path = [PEOPLE_KEYWORD.to_string(), name.clone()];
            // A person's keyword of that name, then a keyword of that name as a typed
            // one is found (Lightroom's flat person keywords among them), then made
            // under *People*.
            let existing: Vec<(i64, i64)> = w
                .read::<PersonRow>(sql!("SELECT id, keyword FROM people"), &[])?
                .into_iter()
                .map(|r| (r.id, r.keyword))
                .collect();
            let key = crate::metadata::keyword_key(&name);
            let named = existing.iter().find(|(_, keyword)| {
                all.iter()
                    .any(|k| k.id == *keyword && crate::metadata::keyword_key(&k.name) == key)
            });
            if let Some((id, _)) = named {
                return Ok(PersonId(*id));
            }
            let keyword = match super::keywords::find_typed_keyword(&all, &path[1..]) {
                Some(keyword) => keyword,
                None => super::keywords::typed_keyword(w, &path)?,
            };
            let id = next_id(w, Ids::People)?;
            w.execute(
                sql!("INSERT INTO people(id, keyword) VALUES (?, ?)"),
                &[&id, &keyword],
            )?;
            Ok(PersonId(id))
        })
    }

    /// Names faces `faces` as `person`: confirmed, out of their groups, no longer
    /// rejected for them, and their photos given the person's keyword. Faces gone
    /// meanwhile are left out.
    pub fn confirm_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<()> {
        self.db.write(|w| {
            let keyword = keyword_of(w, person)?;
            let mut photos = Vec::new();
            for face in faces {
                let Some(was) = face_row(w, *face)? else {
                    continue;
                };
                if was.state == FaceState::Confirmed && was.person != Some(person) {
                    unname(w, *face, &was)?;
                }
                w.execute(
                    sql!("UPDATE faces SET person=?, state='confirmed', cluster=NULL WHERE id=?"),
                    &[&person.0, &face.0],
                )?;
                w.execute(
                    sql!("DELETE FROM face_rejections WHERE face=? AND person=?"),
                    &[&face.0, &person.0],
                )?;
                photos.push(was.photo);
            }
            super::descriptive::apply(w, &photos, keyword)
        })
    }

    /// Makes faces `faces` nobody's: a confirmed face's photo loses the person's keyword
    /// when no other face in it is theirs.
    pub fn unname_faces(&mut self, faces: &[FaceId]) -> Result<()> {
        self.db.write(|w| {
            for face in faces {
                if let Some(was) = face_row(w, *face)? {
                    unname(w, *face, &was)?;
                }
            }
            Ok(())
        })
    }

    /// Remembers that faces `faces` are not `person`: never suggested for them again,
    /// and nobody's if they were theirs.
    pub fn reject_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<()> {
        self.db.write(|w| {
            keyword_of(w, person)?;
            for face in faces {
                let Some(was) = face_row(w, *face)? else {
                    continue;
                };
                if was.person == Some(person) {
                    unname(w, *face, &was)?;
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
    }

    /// Takes back rejections, as when one is undone.
    pub fn unreject_faces(&mut self, faces: &[FaceId], person: PersonId) -> Result<()> {
        self.db.write(|w| {
            for face in faces {
                w.execute(
                    sql!("DELETE FROM face_rejections WHERE face=? AND person=?"),
                    &[&face.0, &person.0],
                )?;
            }
            Ok(())
        })
    }

    /// Writes grouping's answer for `model`'s faces that are not confirmed: each face's
    /// group (`None` when in none) and suggested person. A face confirmed, or rejected
    /// for the person, since grouping read the faces keeps what a person said.
    pub fn save_face_grouping(
        &mut self,
        model: &str,
        groups: &BTreeMap<FaceId, i64>,
        suggestions: &BTreeMap<FaceId, PersonId>,
    ) -> Result<()> {
        self.db.write(|w| {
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
                    "SELECT id, person, state, cluster FROM faces
                     WHERE model=? AND state<>'confirmed'"
                ),
                &[&model],
            )?;
            for row in rows {
                let face = FaceId(row.id);
                let cluster = groups.get(&face).copied();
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
                         AND (?3='unnamed' OR EXISTS (SELECT 1 FROM people p WHERE p.id=?2))"
                    ),
                    &[&cluster, &person, &state, &row.id],
                )?;
            }
            Ok(())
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

    /// Hides `person` from the People view, or shows them again.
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
    pub fn merge_people(&mut self, from: PersonId, into: PersonId) -> Result<()> {
        ensure!(from != into, "A person can't be merged into themselves");
        self.db.write(|w| {
            let old = keyword_of(w, from)?;
            let new = keyword_of(w, into)?;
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
                w.execute(
                    sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                    &[photo, &old],
                )?;
            }
            super::descriptive::apply(w, &photos, new)
        })
    }

    /// Forgets `person`: their faces are nobody's and their rejections go. Their
    /// keyword stays, on the photos too.
    pub fn delete_person(&mut self, person: PersonId) -> Result<()> {
        self.db.write(|w| {
            w.execute(
                sql!("UPDATE faces SET person=NULL, state='unnamed' WHERE person=?"),
                &[&person.0],
            )?;
            w.execute(sql!("DELETE FROM people WHERE id=?"), &[&person.0])?;
            Ok(())
        })
    }

    /// Deletes every face, scan, rejection and person, in one transaction: what
    /// finding people kept, gone. People's keywords stay, on the photos too.
    pub fn delete_face_data(&mut self) -> Result<()> {
        self.db.write(|w| {
            for statement in [
                sql!("DELETE FROM face_rejections"),
                sql!("DELETE FROM faces"),
                sql!("DELETE FROM face_scans"),
                sql!("DELETE FROM people"),
            ] {
                w.execute(statement, &[])?;
            }
            Ok(())
        })
    }
}

row! {
    struct PersonRow {
        id: i64,
        keyword: i64,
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
    w.execute(
        sql!("UPDATE faces SET person=NULL, state='unnamed' WHERE id=?"),
        &[&face.0],
    )?;
    if let (FaceState::Confirmed, Some(person)) = (was.state, was.person) {
        let others: i64 = w.read_one(
            sql!("SELECT count(*) FROM faces WHERE photo=? AND person=? AND state='confirmed'"),
            &[&was.photo, &person.0],
        )?;
        let keyword: Option<i64> =
            w.read_optional(sql!("SELECT keyword FROM people WHERE id=?"), &[&person.0])?;
        if let (0, Some(keyword)) = (others, keyword) {
            w.execute(
                sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                &[&was.photo, &keyword],
            )?;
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
    let same = recorded
        .and_then(|r| serde_json::from_str::<Identity>(&r).ok())
        .is_some_and(|r| r == scan.identity);
    if same {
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
        }
    }
    let old: Vec<Old> = w.read(
        sql!(
            "SELECT id, x, y, w, h, person, state FROM faces
             WHERE photo=? AND model=? ORDER BY id"
        ),
        &[&photo, &scan.model],
    )?;
    let mut taken = BTreeSet::new();
    for face in &scan.faces {
        let bbox = face.bbox.map(f64::from);
        // The old face this one is: the most overlapping not yet taken.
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
        let (person, state) = match same {
            Some(o) if o.state == "confirmed" => (o.person, "confirmed"),
            _ => (None, "unnamed"),
        };
        let id = next_id(w, Ids::Faces)?;
        w.execute(
            sql!(
                "INSERT INTO faces(id, photo, model, x, y, w, h, score, pixels, landmarks,
                     embedding, person, state)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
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
    w.execute(
        sql!(
            "INSERT INTO face_scans(photo, model, identity) VALUES (?, ?, ?)
             ON CONFLICT(photo, model) DO UPDATE SET identity=excluded.identity"
        ),
        &[&photo, &scan.model, &identity],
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
/// doesn't understand (a state or a vector it can't read) is left out.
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
            Some(StoredFace {
                id: FaceId(r.id),
                photo: r.photo,
                model: r.model,
                bbox: [r.x as f32, r.y as f32, r.w as f32, r.h as f32],
                score: r.score as f32,
                pixels: r.pixels as f32,
                landmarks,
                embedding: read_floats(&r.embedding)?,
                person: r.person.map(PersonId),
                state: FaceState::parse(&r.state)?,
                cluster: r.cluster,
            })
        })
        .collect())
}
