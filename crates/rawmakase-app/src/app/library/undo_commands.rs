//! Window-free Library undo command payloads and change queues shared with
//! [`crate::app::shell::undo_log::UndoLog`].
use super::place::Place;
use crate::app::develop::auto_kind::AutoKind;
use crate::catalog::{
    CatalogLocation, CollectionId, EditRowSnapshot, KeywordChange, Member, MetadataSnapshot, Photo,
    PhotoId, RemovedCollections, SavedHistory, SmartRules, StackState,
};
use crate::edit_session::history::Step;
use crate::model::recipe::Recipe;
use crate::model::settings_groups::GroupSelection;
use std::path::PathBuf;

pub use crate::collection_rules::LABELS;

/// A rating, flag or color-label edit applied to one or more catalog photos.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Rating(i32),
    RatingDelta(i32),
    Flag(i32),
    /// Cmd+Up and Cmd+Down: reject, unflagged, pick, one step at a time.
    FlagDelta(i32),
    TogglePick,
    ToggleLabel(String),
    Label(String),
}
impl Edit {
    pub fn values(&self, photo: &Photo) -> (i32, i32, String) {
        let (mut rating, mut flag, mut label) = (photo.rating, photo.flag, photo.label.clone());
        match self {
            Self::Rating(v) => rating = *v,
            Self::RatingDelta(v) => rating = (rating + v).clamp(0, 5),
            Self::Flag(v) => flag = *v,
            Self::FlagDelta(v) => flag = (flag + v).clamp(-1, 1),
            Self::TogglePick => flag = if flag == 1 { 0 } else { 1 },
            Self::ToggleLabel(v) => {
                label = if label == *v {
                    String::new()
                } else {
                    v.clone()
                }
            }
            Self::Label(v) => label = v.clone(),
        }
        (rating, flag, label)
    }
    /// The same edit with its toggle settled by `lead`, the active photo, so
    /// every photo of a batch gets the same value.
    pub fn resolve(self, lead: &Photo) -> Self {
        match self {
            Self::TogglePick => Self::Flag(self.values(lead).1),
            Self::ToggleLabel(_) => Self::Label(self.values(lead).2),
            edit => edit,
        }
    }
}

/// Rating, flag and label of a photo.
pub type Metadata = (PhotoId, i32, i32, String);

/// A metadata change made through the Library, for the shared undo log.
#[derive(Clone, Debug, PartialEq)]
pub struct MetadataCommand {
    /// Orders it among Develop steps made in the same frame.
    pub sequence: u64,
    pub before: Vec<Metadata>,
    pub after: Vec<Metadata>,
    pub place_before: Place,
    pub place_after: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}

/// A change to a collection's photos, for the shared undo log.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub collection: CollectionId,
    /// The photos it added and took out, each with its position, so Undo
    /// and Redo put them back where they were.
    pub added: Vec<Member>,
    pub removed: Vec<Member>,
    /// The other photos the change numbered first (adding after photos
    /// with no position), before and after, so Undo and Redo keep their
    /// order exactly.
    pub renumbered_before: Vec<Member>,
    pub renumbered_after: Vec<Member>,
    pub place_before: Place,
    pub place_after: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}

/// A change to the collections themselves, for the shared undo log.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionTreeCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub change: TreeChange,
    pub place_before: Place,
    pub place_after: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}

/// What a [`CollectionTreeCommand`] changed.
#[derive(Clone, Debug, PartialEq)]
pub enum TreeChange {
    /// Collections or sets made, with the photos they were made with: Undo
    /// deletes them, and `gone` holds them until Redo puts them back.
    Created {
        ids: Vec<CollectionId>,
        gone: Option<RemovedCollections>,
    },
    /// Collections or sets deleted with everything in them: `gone` holds
    /// them until Undo puts them back; Redo deletes them again.
    Deleted {
        ids: Vec<CollectionId>,
        gone: Option<RemovedCollections>,
    },
    Renamed {
        id: CollectionId,
        before: String,
        after: String,
    },
    /// Moved to another set (`None`: the top level).
    Moved {
        id: CollectionId,
        before: Option<CollectionId>,
        after: Option<CollectionId>,
    },
    /// Custom Order's drag: every photo's position `before` and `after`.
    Reordered {
        collection: CollectionId,
        before: Vec<Member>,
        after: Vec<Member>,
    },
    /// Save Quick Collection: collection `id` made of the Quick Collection's
    /// photos, which were taken out of it (`cleared`, with their positions)
    /// when Clear Quick Collection After Saving was on.
    SavedQuick {
        id: CollectionId,
        quick: CollectionId,
        gone: Option<RemovedCollections>,
        cleared: Vec<Member>,
    },
}

impl CollectionTreeCommand {
    /// Takes a photo now removed out of what Undo or Redo would put back:
    /// its id may be given to another photo. The command stays, as it still
    /// changes the collections.
    pub fn forget_photo(&mut self, id: PhotoId) {
        if let TreeChange::Created { gone, .. }
        | TreeChange::Deleted { gone, .. }
        | TreeChange::SavedQuick { gone, .. } = &mut self.change
            && let Some(gone) = gone
        {
            gone.forget_photo(id);
        }
        match &mut self.change {
            TreeChange::SavedQuick { cleared, .. } => cleared.retain(|m| m.0 != id),
            TreeChange::Reordered { before, after, .. } => {
                before.retain(|m| m.0 != id);
                after.retain(|m| m.0 != id);
            }
            _ => {}
        }
        self.place_before.forget_photo(id);
        self.place_after.forget_photo(id);
    }
}

/// A descriptive metadata change, for the shared undo log.
#[derive(Clone, Debug, PartialEq)]
pub struct DescriptiveCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub before: Vec<MetadataSnapshot>,
    pub after: Vec<MetadataSnapshot>,
    pub place_before: Place,
    pub place_after: Place,
    /// Rating, flag and label, for a change that set them too (Read
    /// Metadata from Files); empty otherwise.
    pub ratings_before: Vec<Metadata>,
    pub ratings_after: Vec<Metadata>,
    /// Edit rows replaced by Read Metadata from Files when sidecar or embedded
    /// XMP carried develop settings; empty otherwise.
    pub(crate) edits_before: Vec<EditRowSnapshot>,
    pub(crate) edits_after: Vec<EditRowSnapshot>,
    /// What changed, as the status line said it.
    pub summary: String,
}

impl DescriptiveCommand {
    /// A change made at `sequence`, from `before` to `after`, that sets no ratings.
    pub fn new(
        sequence: u64,
        before: Vec<MetadataSnapshot>,
        after: Vec<MetadataSnapshot>,
        place_before: Place,
        place_after: Place,
        summary: String,
    ) -> Self {
        Self {
            sequence,
            before,
            after,
            place_before,
            place_after,
            ratings_before: Vec::new(),
            ratings_after: Vec::new(),
            edits_before: Vec::new(),
            edits_after: Vec::new(),
            summary,
        }
    }
    /// The change, setting rating, flag and label too.
    pub fn with_ratings(self, before: Vec<Metadata>, after: Vec<Metadata>) -> Self {
        Self {
            ratings_before: before,
            ratings_after: after,
            ..self
        }
    }
    /// The change, replacing photos' develop edits too.
    pub(crate) fn with_edits(
        self,
        before: Vec<EditRowSnapshot>,
        after: Vec<EditRowSnapshot>,
    ) -> Self {
        Self {
            edits_before: before,
            edits_after: after,
            ..self
        }
    }
}

/// A change to the Keyword List, for the shared undo log.
#[derive(Clone, Debug, PartialEq)]
pub struct KeywordCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub change: KeywordChange,
    pub place: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}
impl KeywordCommand {
    /// Takes photo `id` out of the command; it always keeps the keywords.
    pub fn forget_photo(&mut self, id: PhotoId) {
        self.change.before.forget_photo(id);
        self.change.after.forget_photo(id);
        self.place.forget_photo(id);
    }
}

/// A change to stacks, for the shared undo log: the stacks of the photos it
/// touched before and after.
#[derive(Clone, Debug, PartialEq)]
pub struct StackCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub before: StackState,
    pub after: StackState,
    pub place_before: Place,
    pub place_after: Place,
    /// What changed, as the status line said it.
    pub summary: String,
}
impl StackCommand {
    /// Takes photo `id` out of the command; false when nothing of it is left.
    pub fn forget_photo(&mut self, id: PhotoId) -> bool {
        self.before.forget_photo(id);
        self.after.forget_photo(id);
        self.place_before.forget_photo(id);
        self.place_after.forget_photo(id);
        !(self.before.stacks.is_empty() && self.after.stacks.is_empty())
    }
}

/// A smart collection's rules changed in Edit Smart Collection, for Undo.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartRulesCommand {
    /// Orders it among other changes made in the same frame.
    pub sequence: u64,
    pub collection: CollectionId,
    pub before: Option<SmartRules>,
    pub after: SmartRules,
    pub place: Place,
    pub summary: String,
}

/// One photo's edit before and after a Sync.
#[derive(Clone, Debug, PartialEq)]
pub struct Synced {
    pub id: PhotoId,
    pub path: PathBuf,
    /// The edit before, or none when the photo had no RAWmakase edit yet.
    pub before: EditBefore,
    pub after: Recipe,
    /// The History saved with `after`, which Redo writes back.
    pub history: SavedHistory,
    /// The History before the Sync, which Undo writes back (empty when it had none).
    pub history_before: SavedHistory,
    /// The file as the Sync read it: Redo refuses a file changed since.
    pub identity: crate::storage::Identity,
}

/// A photo's edit before a Sync.
#[derive(Clone, Debug, PartialEq)]
pub enum EditBefore {
    Saved(Box<Recipe>),
    /// No RAWmakase edit: Develop started it from `starting`, its Lightroom edit or
    /// the camera defaults. Undo returns the photo to having none.
    None {
        starting: Box<Recipe>,
    },
}
impl EditBefore {
    pub fn recipe(&self) -> &Recipe {
        match self {
            EditBefore::Saved(r) | EditBefore::None { starting: r } => r,
        }
    }
}

/// A photo a Sync left as it was, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncFailure {
    pub name: String,
    pub reason: String,
}

/// A setting a Sync could not apply as asked on one photo (see `Transferred::notes`).
#[derive(Clone, Debug, PartialEq)]
pub struct SyncNote {
    pub name: String,
    pub note: String,
}

/// What a Sync did, in which catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncResult {
    pub change: BatchChange,
    pub catalog: CatalogLocation,
    pub synced: Vec<Synced>,
    pub failed: Vec<SyncFailure>,
    pub notes: Vec<SyncNote>,
    /// What became of the masks it sent, over the photos it wrote and those
    /// it left as they were.
    pub masks: crate::model::settings_groups::MaskTally,
    /// Cancelled before it saved anything: nothing changed.
    pub cancelled: bool,
}

/// A Sync for the shared undo log: every photo's edit before and after it.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncCommand {
    pub sequence: u64,
    pub change: BatchChange,
    pub edits: Vec<Synced>,
}

/// What a batch change does to each photo it applies to.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum BatchChange {
    /// Sync Settings: the open photo's settings in these groups.
    Settings(GroupSelection),
    /// Paste Settings on the selected photos: the copied settings in these
    /// groups, the ones Copy chose. Applied as [`BatchChange::Settings`] is,
    /// with the clipboard as its source.
    Paste(GroupSelection),
    /// Lightroom's Match Total Exposures: each photo's Exposure set so that its
    /// aperture, shutter speed and ISO end up as bright as the open photo.
    #[default]
    MatchTotalExposures,
    /// Lightroom's Auto Settings, measured on each photo as Develop's Auto measures
    /// the open one.
    AutoSettings,
    /// The Negative panel's Auto on each photo with a negative conversion, measured
    /// on that photo through its own conversion and crop; a photo without one is
    /// left as it is.
    NegativeLevels,
    /// A photo source's new negatives: the Negative panel's Film choice and then
    /// its Auto on each photo that has no edit of its own and no conversion; any
    /// other is left as it is. The film, or `None` for the file's own: black &
    /// white for a file that says it is monochrome
    /// ([`Metadata::monochrome`](crate::camera_data::Metadata::monochrome)),
    /// colour for any other. Nothing is guessed from the picture.
    ConvertNegative(Option<crate::model::negative::FilmType>),
    /// Auto Sync's: one or more steps of the open photo.
    AutoSync(Box<AutoSyncChange>),
    /// A Develop preset at 100%, as a click in Develop's Presets panel applies it.
    Preset(Box<BatchPreset>),
    /// Settings an extension proposed, set as the control socket's `set` sets
    /// them.
    Proposed(Box<ProposedSettings>),
    /// Lightroom's Rotate Left or Rotate Right, as the Crop panel's buttons turn
    /// the open photo.
    Turn(crate::model::orientation::QuarterTurn),
    /// Apply each photo's camera viewfinder Aspect Marker (for example Sony's
    /// `0x2049`) as its crop, leaving photos without a marker or with an
    /// existing crop or straighten angle unchanged.
    ApplyAspectMarker,
}

/// What Auto Sync takes from steps of the open photo to each other photo.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoSyncChange {
    /// The groups whose settings the steps changed, among those Synchronize chose.
    pub groups: GroupSelection,
    /// The panels whose switch the steps turned on or off, among those of the
    /// chosen groups.
    pub switches: std::collections::BTreeSet<crate::model::panels::Panel>,
    /// An Auto, measured on each photo, of which each takes only `groups`; without
    /// one, the open photo's settings in `groups` are taken.
    pub measure: Option<AutoKind>,
}

/// An extension's proposal for one photo, as a batch applies it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProposedSettings {
    /// The command that proposed them, which names the History step and Undo.
    pub name: String,
    /// The control layer's parameter names (`exposure`, `band3.sat`) and the
    /// values as their sliders show them.
    pub settings: Vec<(String, f32)>,
}

/// A preset as a batch applies it: read once, when the batch starts.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchPreset {
    pub preset: crate::xmp::Preset,
    /// As the Presets panel shows it.
    pub name: String,
}

impl BatchChange {
    /// The Undo name, and what the status line calls it.
    pub fn name(&self) -> String {
        match self {
            BatchChange::Settings(_) => "Synchronize Settings".into(),
            BatchChange::Paste(_) => "Paste Settings".into(),
            BatchChange::MatchTotalExposures => "Match Total Exposures".into(),
            BatchChange::AutoSettings => "Auto Settings".into(),
            BatchChange::NegativeLevels => "Auto Negative Levels".into(),
            BatchChange::ConvertNegative(_) => "Convert Negatives".into(),
            BatchChange::AutoSync(c) => match c.measure {
                None => "Synchronize Settings".into(),
                Some(AutoKind::Settings) => "Auto Settings".into(),
                Some(AutoKind::WhiteBalance) => "Auto White Balance".into(),
                Some(AutoKind::Negative) => "Auto Negative Levels".into(),
                Some(AutoKind::Slider(slider)) => slider.name(),
            },
            BatchChange::Preset(p) => format!("Apply Preset: {}", p.name),
            BatchChange::Proposed(p) => p.name.clone(),
            BatchChange::Turn(crate::model::orientation::QuarterTurn::Left) => "Rotate Left".into(),
            BatchChange::Turn(crate::model::orientation::QuarterTurn::Right) => {
                "Rotate Right".into()
            }
            BatchChange::ApplyAspectMarker => "Apply Camera Aspect Marker".into(),
        }
    }
    /// Each photo's History step, named as Develop names the same change.
    pub fn step(&self) -> Step {
        match self {
            BatchChange::Preset(p) => Step::new("Preset", &p.name),
            BatchChange::AutoSync(c) if c.measure == Some(AutoKind::WhiteBalance) => {
                Step::new("White Balance", "Auto")
            }
            BatchChange::NegativeLevels => Step::new("Negative", "Auto"),
            BatchChange::ConvertNegative(_) => Step::new("Negative", "Convert"),
            BatchChange::AutoSync(c) if c.measure == Some(AutoKind::Negative) => {
                Step::new("Negative", "Auto")
            }
            // Develop names a turn by its panel.
            BatchChange::Turn(_) => Step::new("Crop", ""),
            BatchChange::ApplyAspectMarker => Step::new("Crop", "Camera Aspect Marker"),
            _ => Step::new(self.name(), ""),
        }
    }
    /// Whether it takes settings from a source photo onto the others.
    pub fn has_source(&self) -> bool {
        matches!(
            self,
            BatchChange::Settings(_)
                | BatchChange::Paste(_)
                | BatchChange::MatchTotalExposures
                | BatchChange::AutoSync(_)
        )
    }
    /// Whether preparing each target may decode its full-size pixels to measure
    /// it. Such batches prepare serially so peak memory stays bounded to one
    /// full-size decode at a time.
    pub(super) fn measures_photo(&self) -> bool {
        match self {
            BatchChange::AutoSettings
            | BatchChange::NegativeLevels
            | BatchChange::ConvertNegative(_) => true,
            BatchChange::AutoSync(c) => c.measure.is_some(),
            BatchChange::Preset(p) => p.preset.measures_photo(),
            _ => false,
        }
    }
}

/// Pending Library undoable changes queued until drained into [`crate::app::shell::undo_log::UndoLog`].
#[derive(Default)]
pub struct LibraryChanges {
    pub metadata: Vec<MetadataCommand>,
    pub collection: Vec<CollectionCommand>,
    pub collection_tree: Vec<CollectionTreeCommand>,
    pub descriptive: Vec<DescriptiveCommand>,
    pub stack: Vec<StackCommand>,
    pub keyword: Vec<KeywordCommand>,
    pub smart: Vec<SmartRulesCommand>,
}

impl LibraryChanges {
    pub fn take_metadata(&mut self) -> Vec<MetadataCommand> {
        std::mem::take(&mut self.metadata)
    }
    pub fn take_collection(&mut self) -> Vec<CollectionCommand> {
        std::mem::take(&mut self.collection)
    }
    pub fn take_collection_tree(&mut self) -> Vec<CollectionTreeCommand> {
        std::mem::take(&mut self.collection_tree)
    }
    pub fn take_descriptive(&mut self) -> Vec<DescriptiveCommand> {
        std::mem::take(&mut self.descriptive)
    }
    pub fn take_stack(&mut self) -> Vec<StackCommand> {
        std::mem::take(&mut self.stack)
    }
    pub fn take_keyword(&mut self) -> Vec<KeywordCommand> {
        std::mem::take(&mut self.keyword)
    }
    pub fn take_smart(&mut self) -> Vec<SmartRulesCommand> {
        std::mem::take(&mut self.smart)
    }
}

/// What `apply_proposal` did to one photo.
#[derive(Debug)]
pub enum ProposedOutcome {
    /// Written as one History step, or (`None`) left as it was because the
    /// change changes nothing on it.
    Applied(Option<Box<Synced>>),
    /// Its edit, metadata or file changed since it was read: not written.
    Moved,
    /// It couldn't be prepared or written, and why: not written.
    Failed(String),
}

/// What `apply_proposal` did.
#[derive(Debug)]
pub struct ProposalOutcome {
    /// False when it was cancelled, or no longer admitted when it came to
    /// write: then nothing at all was written and `photos` is empty.
    pub admitted: bool,
    /// Each photo by its index in the proposal, in that order.
    pub photos: Vec<(usize, ProposedOutcome)>,
}
