//! Window-free selection types and worker result payloads for Select Subject,
//! Sky, Background and extension mask generators.
use crate::model::masks::{BitmapMask, BitmapSource, FEATURE_OBJECT, FEATURE_SKY, MaskId, MaskOp};
use rawmakase_extensions::protocol::message::NeedsSetup;

/// The bundled AI masks' selections, as their saved masks name them:
/// Subject, Sky, Background, the same coverage as Subject with the component
/// inverted, so adding a brush to it still adds coverage, and Object,
/// anything picked with clicks and boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Subject,
    Sky,
    Background,
    Object,
}

/// Which selection a generated component is, from where it came from and whether it
/// is inverted (Background is an inverted subject).
pub fn feature_of(b: &BitmapMask, invert: bool) -> Feature {
    match b.source.as_ref().map(|s| s.feature.as_str()) {
        Some(FEATURE_SKY) => Feature::Sky,
        Some(FEATURE_OBJECT) => Feature::Object,
        _ if invert => Feature::Background,
        _ => Feature::Subject,
    }
}

/// What a finished selection does to the edit. A mask is named by its
/// identity in the edit session, so a request kept for later (on a card,
/// while aiming, during a setup) joins the mask it was made for wherever
/// that mask is then, or none once it is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A new mask holding the selection.
    NewMask,
    /// A component of the selected mask, combined with `op`.
    Component { mask: MaskId, op: MaskOp },
    /// Replace the raster of one generated component, keeping everything
    /// else. The component is named by its place in its mask.
    Regenerate { mask: MaskId, component: usize },
}
impl Target {
    /// The mask it names, if it names one.
    pub fn mask(self) -> Option<MaskId> {
        match self {
            Self::NewMask => None,
            Self::Component { mask, .. } | Self::Regenerate { mask, .. } => Some(mask),
        }
    }
}

/// Why a selection did not make a mask; the drawer says so with a way to try again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// The model found nothing; no mask is made.
    NoSubject,
    NoSky,
    /// Nothing at the clicked place.
    NothingThere,
    /// An extension's generator found nothing by itself.
    NothingFound,
    /// The generator has to be set up (its model downloaded) first.
    NeedsSetup(NeedsSetup),
    /// The inference runtime could not be loaded or has no support here.
    RuntimeUnavailable(String),
    Failed(String),
}
impl Failure {
    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "Cancelled".into(),
            Self::NoSubject => "No person or animal found".into(),
            Self::NoSky => "No sky found".into(),
            Self::NothingThere => {
                "Nothing found there. Click directly on an object or drag a box around it.".into()
            }
            Self::NothingFound => "Nothing found".into(),
            Self::NeedsSetup(setup) => format!("{} has to be downloaded first", setup.what),
            Self::RuntimeUnavailable(why) => format!("Selection is unavailable here: {why}"),
            Self::Failed(why) => format!("Selection failed: {why}"),
        }
    }
}

/// A raster a selection produced, registered in the mask asset store.
#[derive(Debug)]
pub struct Generated {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub source: BitmapSource,
    /// Candidate index (`0..candidates`, ordered smallest to largest) when the
    /// generator offered more than one scope for the prompt.
    pub candidate: Option<u8>,
    /// Number of distinct candidate scopes offered for the prompt, when > 1.
    pub candidates: Option<u8>,
}

/// A selection's outcome, tagged with what it was started for.
pub struct Done {
    /// The photo's load, and the task generation, it was started under.
    pub load: u64,
    pub generation: u64,
    pub result: Result<Generated, Failure>,
}
