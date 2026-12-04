//! Window-free worker payload types for AI Remove.
use crate::model::retouch::RetouchPatch;

/// Why AI Remove made no spot; the drawer says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Cancelled,
    /// The extension has to be set up first (an API key); its message.
    NeedsSetup(String),
    /// The service can't be reached or won't work now; why.
    Unavailable(String),
    /// The service declined the region's content; why.
    Refused(String),
    /// The generator needs something from the user first (a prompt in its
    /// panel); what, in its words.
    NeedsInput(String),
    Failed(String),
}
impl Failure {
    /// What the tool says, about the generator called `name` (`AI Replace`).
    pub(in crate::app) fn message(&self, name: &str) -> String {
        match self {
            Self::Cancelled => format!("{name} cancelled"),
            Self::NeedsSetup(why) => format!("{name} needs setting up: {why}"),
            Self::Unavailable(why) => format!("{name} is unavailable: {why}"),
            Self::Refused(why) => format!("The service declined this area: {why}"),
            Self::NeedsInput(what) => what.clone(),
            Self::Failed(why) => format!("{name} failed: {why}"),
        }
    }
}

/// A patch a request produced, registered unsaved in the asset store.
#[derive(Debug)]
pub(crate) struct Generated {
    pub(crate) patch: RetouchPatch,
}

/// A request's outcome, tagged with what it was started for.
pub(crate) struct Done {
    pub(crate) load: u64,
    pub(crate) generation: u64,
    pub(crate) result: Result<Generated, Failure>,
}
