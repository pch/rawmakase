//! What smart collection rules read of every photo, in a few queries rather
//! than one per photo: the default language of each title and caption, the
//! creators, the keyword tree with each photo's keywords, and what each
//! saved edit does. The session assembles them into
//! `collection_rules::Entry` values.
use super::db::{Reads, sql};
use super::value::row;
use super::{Catalog, CollectionKind, FolderId, PhotoId};
use crate::metadata::DEFAULT_LANG;
use anyhow::Result;
use rawmakase_model::collection_rules::EditFacts;
use std::collections::HashMap;

/// The photo columns smart-collection rules inspect, read without sorting,
/// stack joins, keyword labels, or `lightroom_develop` blobs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulePhoto {
    pub id: PhotoId,
    pub folder: FolderId,
    pub filename: String,
    pub captured: String,
    pub rating: i32,
    pub flag: i32,
    pub label: String,
    pub copy_name: String,
    pub master: Option<PhotoId>,
}

row! {
    struct RulePhotoRow {
        id: PhotoId,
        folder: FolderId,
        filename: String,
        captured: String,
        rating: i32,
        flag: i32,
        label: String,
        copy_name: String,
        master: Option<PhotoId>,
    }
}

impl From<RulePhotoRow> for RulePhoto {
    fn from(r: RulePhotoRow) -> Self {
        Self {
            id: r.id,
            folder: r.folder,
            filename: r.filename,
            captured: r.captured,
            rating: r.rating,
            flag: r.flag,
            label: r.label,
            copy_name: r.copy_name,
            master: r.master,
        }
    }
}

row! {
    struct TextRow {
        photo: PhotoId,
        field: String,
        lang: String,
        value: String,
    }
}

row! {
    struct CreatorRow {
        photo: PhotoId,
        name: String,
    }
}

row! {
    struct LocatedRow {
        photo: PhotoId,
        at: bool,
    }
}

row! {
    struct NoteRow {
        photo: PhotoId,
        text: String,
    }
}

row! {
    struct EditRow {
        id: PhotoId,
        recipe: Option<String>,
        lightroom: Option<String>,
    }
}

/// Assembles [`RuleTexts`] per photo from the four descriptive-text queries.
fn assemble_rule_texts(
    texts: Vec<TextRow>,
    creators: Vec<CreatorRow>,
    located: Vec<LocatedRow>,
    notes: Vec<NoteRow>,
) -> HashMap<PhotoId, RuleTexts> {
    let mut out: HashMap<PhotoId, RuleTexts> = HashMap::new();
    // The first language seen, unless `x-default` comes later.
    let mut chosen_default: HashMap<(PhotoId, String), bool> = HashMap::new();
    for t in texts {
        let is_default = t.lang == DEFAULT_LANG;
        let seen = chosen_default.get(&(t.photo, t.field.clone())).copied();
        if seen == Some(true) || (seen == Some(false) && !is_default) {
            continue;
        }
        chosen_default.insert((t.photo, t.field.clone()), is_default);
        let entry = out.entry(t.photo).or_default();
        match t.field.as_str() {
            "title" => entry.title = t.value,
            "caption" => entry.caption = t.value,
            _ => entry.copyright = t.value,
        }
    }
    for c in creators {
        out.entry(c.photo).or_default().creators.push(c.name);
    }
    for l in located {
        out.entry(l.photo).or_default().gps = Some(l.at);
    }
    for n in notes {
        out.entry(n.photo).or_default().note = n.text;
    }
    out
}

/// Resolves one photo's [`EditFacts`] from its stored RAWmakase or Lightroom
/// edit columns. Genuine unreadable recipes fall back to `adjusted = true`,
/// while read cancellation propagates as [`rawmakase_cancel::Cancelled`].
fn edit_facts_from_row(db: &super::db::Db, e: &EditRow) -> Result<EditFacts> {
    let mut facts = EditFacts {
        adjusted: true,
        ..EditFacts::default()
    };
    if let Some(recipe) = &e.recipe {
        // The stored form names its profile and calibration, which only a read
        // through the catalog's assets resolves.
        let source = super::recipe_assets::ReadsSource(db);
        match crate::model::stored_recipe::from_text(&source, recipe) {
            Ok(recipe) => {
                facts.cropped = recipe.crop != [0., 0., 1., 1.];
                facts.grayscale = recipe.treatment() == crate::model::recipe::Treatment::BlackWhite;
            }
            Err(_) => {
                db.check_cancelled()?;
            }
        }
    } else if let Some((cropped, grayscale)) = e
        .lightroom
        .as_deref()
        .and_then(rawmakase_interop::lr_develop::edit_facts)
    {
        facts.cropped = cropped;
        facts.grayscale = grayscale;
    }
    Ok(facts)
}

/// A photo's searchable descriptive text, as rules compare it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleTexts {
    /// The default language's title, else the first language's.
    pub title: String,
    pub caption: String,
    pub copyright: String,
    /// In order.
    pub creators: Vec<String>,
    /// Whether it has a GPS location: `Some(false)` when cleared, `None`
    /// when the catalog keeps none, its file's own being unknown here.
    pub gps: Option<bool>,
    /// Its note; empty for none.
    pub note: String,
}

/// A keyword of the catalog's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeywordNode {
    pub id: i64,
    pub name: String,
    pub parent: Option<i64>,
}

impl Catalog {
    /// Every photo's fields needed by smart-collection rules, read in one
    /// unordered scan without stack joins, folder counts, or develop blobs.
    pub fn rule_photos(&self) -> Result<Vec<RulePhoto>> {
        let rows: Vec<RulePhotoRow> = self.db.read(
            sql!(
                "SELECT id, folder, filename, captured, rating, flag, label, copy_name, master_id
                 FROM photos"
            ),
            &[],
        )?;
        Ok(rows.into_iter().map(RulePhoto::from).collect())
    }
    /// One photo's fields needed by smart-collection rules, by primary key.
    pub fn rule_photo(&self, id: PhotoId) -> Result<Option<RulePhoto>> {
        let row: Option<RulePhotoRow> = self.db.read_optional(
            sql!(
                "SELECT id, folder, filename, captured, rating, flag, label, copy_name, master_id
                 FROM photos WHERE id = ?"
            ),
            &[&id],
        )?;
        Ok(row.map(RulePhoto::from))
    }
    /// Names of the static (non-system, non-smart) collections containing `id`.
    pub fn static_collection_names_of(&self, id: PhotoId) -> Result<Vec<String>> {
        row! {
            struct CollectionNameRow {
                name: String,
                kind: String,
            }
        }
        let rows: Vec<CollectionNameRow> = self.db.read(
            sql!(
                "SELECT c.name, c.kind FROM collection_photos cp
                 JOIN collections c ON c.id = cp.collection
                 WHERE cp.photo = ?
                 ORDER BY c.name, c.id"
            ),
            &[&id],
        )?;
        Ok(rows
            .into_iter()
            .filter(|r| {
                CollectionKind::from_lightroom(&r.kind, &r.name) == CollectionKind::Collection
            })
            .map(|r| r.name)
            .collect())
    }
    /// Keyword ids attached to photo `id`.
    pub fn keyword_ids_of(&self, id: PhotoId) -> Result<Vec<i64>> {
        self.db.read(
            sql!("SELECT keyword FROM photo_keywords WHERE photo = ? ORDER BY keyword"),
            &[&id],
        )
    }
    /// One keyword node by id, for incremental ancestor walks.
    pub fn keyword_node(&self, id: i64) -> Result<Option<KeywordNode>> {
        row! {
            struct Node {
                id: i64,
                name: String,
                parent: Option<i64>,
            }
        }
        let node: Option<Node> = self.db.read_optional(
            sql!("SELECT id, name, parent FROM keywords WHERE id = ?"),
            &[&id],
        )?;
        Ok(node.map(|n| KeywordNode {
            id: n.id,
            name: n.name,
            parent: n.parent,
        }))
    }
    /// Synonyms of keyword `id`, for incremental keyword matching.
    pub fn keyword_synonyms_of(&self, id: i64) -> Result<Vec<String>> {
        self.db.read(
            sql!("SELECT name FROM keyword_synonyms WHERE keyword = ? ORDER BY name"),
            &[&id],
        )
    }
    /// Every photo's title, caption, copyright, creators, GPS location and
    /// note that are set; a photo with none is left out.
    pub fn rule_texts(&self) -> Result<HashMap<PhotoId, RuleTexts>> {
        let texts: Vec<TextRow> = self.db.read(
            sql!(
                "SELECT photo, field, lang, value FROM photo_text
                 WHERE field IN ('title', 'caption', 'copyright')
                 ORDER BY photo, field, position"
            ),
            &[],
        )?;
        let creators: Vec<CreatorRow> = self.db.read(
            sql!("SELECT photo, name FROM photo_creators ORDER BY photo, position"),
            &[],
        )?;
        let located: Vec<LocatedRow> = self.db.read(
            sql!(
                "SELECT photo, (cleared = 0 AND lat IS NOT NULL AND lon IS NOT NULL)
                 FROM photo_location"
            ),
            &[],
        )?;
        let notes: Vec<NoteRow> = self
            .db
            .read(sql!("SELECT photo, text FROM photo_notes"), &[])?;
        Ok(assemble_rule_texts(texts, creators, located, notes))
    }
    /// One photo's searchable descriptive text, GPS flag, and note, read by
    /// primary/prefix index.
    pub fn rule_texts_of(&self, id: PhotoId) -> Result<Option<RuleTexts>> {
        let texts: Vec<TextRow> = self.db.read(
            sql!(
                "SELECT photo, field, lang, value FROM photo_text
                 WHERE photo = ? AND field IN ('title', 'caption', 'copyright')
                 ORDER BY field, position"
            ),
            &[&id],
        )?;
        let creators: Vec<CreatorRow> = self.db.read(
            sql!("SELECT photo, name FROM photo_creators WHERE photo = ? ORDER BY position"),
            &[&id],
        )?;
        let located: Vec<LocatedRow> = self.db.read(
            sql!(
                "SELECT photo, (cleared = 0 AND lat IS NOT NULL AND lon IS NOT NULL)
                 FROM photo_location WHERE photo = ?"
            ),
            &[&id],
        )?;
        let notes: Vec<NoteRow> = self.db.read(
            sql!("SELECT photo, text FROM photo_notes WHERE photo = ?"),
            &[&id],
        )?;
        Ok(assemble_rule_texts(texts, creators, located, notes).remove(&id))
    }
    /// Every keyword, with its parent.
    pub fn keyword_tree(&self) -> Result<Vec<KeywordNode>> {
        keyword_tree(&self.db)
    }
    /// Every photo's keywords, as (photo, keyword id).
    pub fn photo_keyword_ids(&self) -> Result<Vec<(PhotoId, i64)>> {
        row! {
            struct Tag {
                photo: PhotoId,
                keyword: i64,
            }
        }
        let tags: Vec<Tag> = self.db.read(
            sql!("SELECT photo, keyword FROM photo_keywords ORDER BY photo, keyword"),
            &[],
        )?;
        Ok(tags.into_iter().map(|t| (t.photo, t.keyword)).collect())
    }
}

impl Catalog {
    /// What each photo with a saved edit (RAWmakase's, else Lightroom's) does,
    /// for Has Adjustments, Cropped and Treatment rules: a saved edit counts
    /// as adjusted; the crop and Black & White come from RAWmakase's recipe,
    /// else from Lightroom's `HasCrop` and Treatment
    /// ([`rawmakase_interop::lr_develop::grayscale`]). An edit that
    /// can't be read counts as adjusted, neither cropped nor Black & White.
    pub fn edit_facts(&self) -> Result<HashMap<PhotoId, EditFacts>> {
        let edits: Vec<EditRow> = self.db.read(
            sql!(
                "SELECT id, recipe, lightroom_develop FROM photos
                 WHERE recipe IS NOT NULL OR length(COALESCE(lightroom_develop, '')) > 0"
            ),
            &[],
        )?;
        let mut out = HashMap::with_capacity(edits.len());
        for (i, e) in edits.into_iter().enumerate() {
            if i & 255 == 0 {
                self.db.check_cancelled()?;
            }
            let facts = edit_facts_from_row(&self.db, &e)?;
            out.insert(e.id, facts);
        }
        Ok(out)
    }
    /// What photo `id`'s saved edit does, or `None` when it has neither a
    /// RAWmakase nor a Lightroom edit.
    pub fn edit_facts_of(&self, id: PhotoId) -> Result<Option<EditFacts>> {
        let edit: Option<EditRow> = self.db.read_optional(
            sql!(
                "SELECT id, recipe, lightroom_develop FROM photos
                 WHERE id = ?
                   AND (recipe IS NOT NULL OR length(COALESCE(lightroom_develop, '')) > 0)"
            ),
            &[&id],
        )?;
        edit.map(|e| edit_facts_from_row(&self.db, &e)).transpose()
    }
}

/// [`Catalog::keyword_tree`], read through `db`.
pub(super) fn keyword_tree(db: &impl Reads) -> Result<Vec<KeywordNode>> {
    row! {
        struct Node {
            id: i64,
            name: String,
            parent: Option<i64>,
        }
    }
    let nodes: Vec<Node> = db.read(
        sql!("SELECT id, name, parent FROM keywords ORDER BY id"),
        &[],
    )?;
    Ok(nodes
        .into_iter()
        .map(|n| KeywordNode {
            id: n.id,
            name: n.name,
            parent: n.parent,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::TextField;

    #[test]
    fn rule_inputs_are_read_for_every_photo_at_once() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        for name in ["a.jpg", "b.jpg"] {
            image::RgbImage::new(4, 4).save(folder.join(name))?;
        }
        let mut catalog = Catalog::create(&directory.path().join("c.rawmakase"))?;
        catalog.add_folder(&folder)?;
        let photos = catalog.photos()?;
        let (a, b) = (photos[0].id, photos[1].id);
        catalog.set_text(&[a], TextField::Title, "Temple")?;
        catalog.set_text(&[a, b], TextField::Caption, "Kyoto")?;
        catalog.set_creators(&[b], &["Ann".into(), "Bo".into()])?;
        catalog.add_keywords(&[a], &[vec!["Places".into(), "Japan".into()]])?;
        let texts = catalog.rule_texts()?;
        assert_eq!(texts[&a].title, "Temple");
        assert_eq!(texts[&b].caption, "Kyoto");
        assert_eq!(texts[&b].creators, ["Ann", "Bo"]);
        assert_eq!(texts[&b].gps, None);
        let tree = catalog.keyword_tree()?;
        let japan = tree.iter().find(|k| k.name == "Japan").unwrap();
        let places = tree.iter().find(|k| k.name == "Places").unwrap();
        assert_eq!(japan.parent, Some(places.id));
        assert_eq!(catalog.photo_keyword_ids()?, [(a, japan.id)]);
        // Per-photo lookups match the bulk queries and leave out Quick Collection.
        let quick = catalog.quick_collection()?;
        catalog.change_collection(quick, &[a], &[])?;
        let fav = catalog.create_collection(CollectionKind::Collection, "Favorites", None)?;
        catalog.change_collection(fav, &[a], &[])?;
        let rule_photos = catalog.rule_photos()?;
        assert_eq!(rule_photos.len(), 2);
        let one = catalog.rule_photo(a)?.unwrap();
        assert_eq!(one.id, a);
        let expected_folder = catalog
            .folders()?
            .into_iter()
            .find(|f| f.id == one.folder)
            .unwrap()
            .path;
        assert_eq!(
            catalog.folder_path(one.folder)?,
            Some(expected_folder.clone())
        );
        assert_eq!(
            catalog.folder_paths()?.get(&one.folder),
            Some(&expected_folder)
        );
        assert_eq!(catalog.static_collection_names_of(a)?, ["Favorites"]);
        assert!(catalog.static_collection_names_of(b)?.is_empty());
        assert_eq!(catalog.keyword_ids_of(a)?, [japan.id]);
        assert!(catalog.keyword_ids_of(b)?.is_empty());
        assert_eq!(catalog.keyword_node(japan.id)?, Some(japan.clone()));
        assert_eq!(catalog.rule_texts_of(a)?, texts.get(&a).cloned());
        assert_eq!(catalog.rule_texts_of(b)?, texts.get(&b).cloned());
        assert_eq!(catalog.edit_facts_of(a)?, None);
        assert_eq!(catalog.edit_time_of(a)?, None);
        Ok(())
    }
}
