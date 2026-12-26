use std::path::PathBuf;
#[derive(Clone, Debug, Default)]
pub struct Photo {
    pub id: super::PhotoId,
    pub folder: super::FolderId,
    pub path: PathBuf,
    pub filename: String,
    pub captured: String,
    pub rating: i32,
    pub flag: i32,
    pub label: String,
    pub format: String,
    pub copy_name: String,
    /// The photo this one is a virtual copy of; `None` for a master.
    pub master: Option<super::PhotoId>,
    /// Its place in a folder stack, if it is in one.
    pub stack: Option<super::StackPlace>,
    /// Its keywords as the Library names them (see [`super::keyword_labels`]),
    /// each whole: a name read from XMP may hold a comma.
    pub keywords: Vec<String>,
    /// The keywords themselves, by id.
    pub keyword_ids: Vec<i64>,
    pub has_lightroom_edits: bool,
    /// Lightroom's absolute orientation for file previews, unless a saved recipe takes precedence.
    pub orientation: Option<crate::model::orientation::Orientation>,
    /// It has a saved edit, RAWmakase's or Lightroom's: what Has Adjustments
    /// and the filter bar's Edited count.
    pub edited: bool,
    /// Non-XMP companion sidecar extensions paired with this photo's master
    /// (for example `["JPG"]` or `["JPG", "WAV"]`), sorted deterministically.
    pub sidecars: Vec<String>,
}
impl Photo {
    /// Whether this photo has a paired JPEG sidecar (`jpg`, `jpeg`, or `jpe`,
    /// case-insensitive).
    pub fn has_jpeg_sidecar(&self) -> bool {
        self.sidecars
            .iter()
            .any(|ext| super::paired_sidecars::is_jpeg_ext(ext))
    }
    /// The filename as shown in Grid, Loupe, Filmstrip, and Photo Info
    /// overlays: appends `"+JPEG"` when a JPEG sidecar is paired, leaving
    /// [`Self::filename`] unchanged.
    pub fn display_name(&self) -> String {
        if self.has_jpeg_sidecar() {
            format!("{}+JPEG", self.filename)
        } else {
            self.filename.clone()
        }
    }
    /// The capture time as Lightroom shows it, "29/06/2016 18:24:27.000";
    /// empty when there is none.
    pub fn capture_text(&self) -> String {
        let c = &self.captured;
        let part = |range: std::ops::Range<usize>| c.get(range).unwrap_or("");
        if c.len() < 19 {
            return c.clone();
        }
        format!(
            "{}/{}/{} {}",
            part(8..10),
            part(5..7),
            part(0..4),
            part(11..c.len())
        )
    }
}
#[derive(Clone, Debug)]
pub struct Folder {
    pub relative: String,
    pub id: super::FolderId,
    pub root: super::RootId,
    pub path: PathBuf,
    pub count: usize,
}
#[derive(Clone, Debug)]
pub struct Collection {
    pub id: super::CollectionId,
    pub name: String,
    pub parent: Option<super::CollectionId>,
    pub kind: CollectionKind,
    /// Photos can be added to it and taken out of it by hand: a plain
    /// collection, the Quick Collection included, but not a saved print,
    /// book, slideshow or web creation, which [`CollectionKind::Collection`]
    /// also covers.
    pub takes_photos: bool,
}
/// The name Lightroom gives its Quick Collection.
pub const QUICK_COLLECTION: &str = "quick collection";
/// What a Lightroom collection row is, from its `creationId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    /// A collection set: holds collections and other sets, never photos.
    Set,
    /// A collection, or a saved print, book, slideshow or web creation.
    Collection,
    /// A smart collection: its photos are the ones its rules match.
    Smart,
    /// Lightroom's own: the Quick Collection and unsaved creations.
    System,
}
impl CollectionKind {
    pub fn from_lightroom(creation_id: &str, name: &str) -> Self {
        match creation_id {
            "com.adobe.ag.library.group" => Self::Set,
            "com.adobe.ag.library.smart_collection" => Self::Smart,
            // Lightroom keeps its Quick Collection as a plain collection by this name.
            "com.adobe.ag.library.collection" if name == QUICK_COLLECTION => Self::System,
            id if id.ends_with(".unsaved") => Self::System,
            _ => Self::Collection,
        }
    }
}
