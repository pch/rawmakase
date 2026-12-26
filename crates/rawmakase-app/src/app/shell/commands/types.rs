//! Window-free command types, error/result types and automation turn state
//! shared by UI, control devices and the local control socket.
use super::output;
use crate::app::library::undo_commands::{Edit as MetadataEdit, LABELS};
use crate::app::task::lifecycle::Stopping;
use crate::catalog::PhotoId;
use crate::model::recipe::Recipe;
use crate::session::{PanelChange, WorkspacePanel};
use serde::Serialize;

pub use super::preset::PresetTarget;
pub use super::profile::ProfileTarget;
pub use crate::app::develop::ops::Param;
pub use rawmakase_protocol::{CurveChannel, PROTOCOL};

/// Who sent a command, so a gesture ([`TurnScope`]) never joins commands of two
/// senders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The control socket, its legacy `cc` and `note` commands included.
    Socket,
    /// A control device of an extension's adapter: `device` (the host's
    /// number for it) of the program start `session`, in its connection
    /// `epoch`. A new epoch, after a reconnection, or a new start of the
    /// program starts new gestures.
    Device {
        session: u64,
        device: u64,
        epoch: u64,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub struct TurnScope(pub Source, pub Param, pub Option<usize>, pub u64, pub usize);

/// How long a control-surface dial turn waits after its last tick before
/// committing as one History step.
pub const TURN_PAUSE: std::time::Duration = std::time::Duration::from_millis(400);

#[derive(Default)]
pub struct Automation {
    pub revision: u64,
    observed: Option<(u64, Recipe)>,
    outputs: output::Outputs,
    turn: Option<(
        std::time::Instant,
        TurnScope,
        crate::edit_session::GestureId,
    )>,
}

impl Automation {
    /// Reconciles the observed recipe state for `generation` and bumps
    /// `revision` whenever the open photo or its recipe changed.
    pub fn sync_revision(&mut self, generation: u64, recipe: &Recipe) {
        if let Some((seen_generation, seen_recipe)) = &self.observed
            && *seen_generation == generation
            && seen_recipe == recipe
        {
            return;
        }
        if self.observed.is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
        self.observed = Some((generation, recipe.clone()));
    }
    /// Whether output job `id` has finished, or does not exist.
    pub fn job_finished(&self, id: u64) -> bool {
        self.outputs.finished(id)
    }
    /// Current state of output job `id`.
    pub fn output_state(&self, id: u64) -> Result<output::OutputState> {
        self.outputs.state(id)
    }
    /// Starts an output job on the automation outputs manager.
    pub fn outputs_mut(&mut self) -> &mut output::Outputs {
        &mut self.outputs
    }
    /// Whether an export or preview job a command started is still running, and
    /// not cancelled.
    pub fn outputs_running(&self) -> bool {
        self.outputs.any_running()
    }
    /// An output job that runs until cancelled, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_running_output(&mut self) {
        self.outputs.hold_running();
    }
    /// Cancels the export and preview jobs commands started.
    pub fn cancel_outputs(&self) {
        self.outputs.cancel_all();
    }
    /// The export and preview jobs commands started, cancelled, to wait for at exit.
    pub fn stop_outputs(&mut self) -> Vec<Stopping> {
        self.outputs.stop()
    }
    #[allow(dead_code)]
    pub fn turning(&self) -> bool {
        self.turning_at(std::time::Instant::now())
    }
    pub fn turning_at(&self, now: std::time::Instant) -> bool {
        self.turn
            .is_some_and(|(at, ..)| now.saturating_duration_since(at) < TURN_PAUSE)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_turn(&self) -> bool {
        self.turn.is_some()
    }
    pub fn turn_gesture(&self) -> Option<crate::edit_session::GestureId> {
        self.turn.map(|(_, _, id)| id)
    }
    /// Continues an active turn when `now` is within [`TURN_PAUSE`] and the
    /// scope matches, refreshing its timestamp and returning its gesture id.
    pub fn continue_turn(
        &mut self,
        now: std::time::Instant,
        scope: TurnScope,
    ) -> Option<crate::edit_session::GestureId> {
        if self.turning_at(now)
            && let Some((_, existing, id)) = self.turn
            && existing == scope
        {
            self.turn = Some((now, scope, id));
            return Some(id);
        }
        None
    }
    /// Starts a new turn gesture for `scope` at `now`.
    pub fn begin_turn(
        &mut self,
        now: std::time::Instant,
        scope: TurnScope,
        id: crate::edit_session::GestureId,
    ) {
        self.turn = Some((now, scope, id));
    }
    /// Rewinds the active turn's timestamp to `at`, for deterministic tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_turn_at(&mut self, at: std::time::Instant) {
        self.turn = self.turn.map(|(_, scope, id)| (at, scope, id));
    }
    pub fn end_turn(&mut self) {
        self.turn = None;
    }
    /// Who sent the gesture in progress, if any.
    pub fn turn_source(&self) -> Option<Source> {
        self.turn.map(|(_, TurnScope(source, ..), _)| source)
    }
}

/// A command's [`rawmakase_protocol::Target`], its photo id typed.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub photo_id: Option<PhotoId>,
    pub generation: Option<u64>,
    pub revision: Option<u64>,
    /// A mask index from state. Requires generation and revision guards, since
    /// masks have no persistent IDs and can be removed or reordered by the UI.
    pub mask: Option<usize>,
}

impl From<rawmakase_protocol::Target> for Target {
    fn from(t: rawmakase_protocol::Target) -> Self {
        Self {
            photo_id: t.photo_id.map(PhotoId),
            generation: t.generation,
            revision: t.revision,
            mask: t.mask,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    pub operation: Operation,
    pub target: Target,
}
impl Command {
    pub fn new(operation: Operation) -> Self {
        Self {
            operation,
            target: Target::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Operation {
    State,
    Capabilities,
    Photos {
        query: String,
        /// Only photos whose capture time begins with this: a day, month or year.
        captured: Option<String>,
        offset: usize,
        limit: usize,
    },
    /// The collections and sets, as the Collections panel shows them.
    Collections,
    /// Create Collection… (`set` false, with `photos` as Include selected
    /// photos puts them in) or Create Collection Set….
    CreateCollection {
        set: bool,
        name: String,
        parent: Option<crate::catalog::CollectionId>,
        photos: Vec<PhotoId>,
    },
    /// Adds `photos` to `collection` (`add`) or takes them out of it.
    ChangeCollection {
        collection: crate::catalog::CollectionId,
        photos: Vec<PhotoId>,
        add: bool,
    },
    /// Sets `photo`'s Title, Caption and Note, those given, as one step.
    PhotoText {
        photo: PhotoId,
        title: Option<String>,
        caption: Option<String>,
        note: Option<String>,
    },
    /// The develop presets, of one group or all.
    Presets {
        group: Option<String>,
    },
    Preset(PresetTarget),
    /// The camera profiles that fit the open photo in Develop, of one group or all.
    Profiles {
        group: Option<String>,
    },
    /// Sets the open photo's camera profile (and optional Profile Amount,
    /// `0.0..=2.0`), or adjusts the active profile's amount when `target` is
    /// [`ProfileTarget::Current`].
    Profile {
        target: ProfileTarget,
        amount: Option<f32>,
    },
    Set(Param, f32),
    SetParameters(Vec<(Param, f32)>),
    Curve(CurveChannel, Vec<[f32; 2]>),
    Crop(CropCommand),
    Adjust(Param, i32),
    ControlValue(Param, u8),
    Action(Action),
    Metadata {
        edit: MetadataEdit,
        advance: bool,
    },
    Open(PhotoTarget),
    Search(String),
    Module(bool),
    Navigate(i32),
    DeviceNavigate(i32),
    Save,
    Output {
        path: std::path::PathBuf,
        /// Resize to Fit mode and size; `None` exports at full size.
        fit: Option<crate::export_settings::Fit>,
        /// The color space: an export's choice, sRGB for a preview.
        space: crate::color::OutputSpace,
        /// Output quality (`1..=100`) for JPEG and lossy JPEG XL; `None` uses the default (`92`).
        quality: Option<u8>,
        /// Resolution tag in pixels per inch (`1..=10_000`); `None` uses the default (`240`).
        ppi: Option<u32>,
        /// Post-resize output sharpening; `None` disables it.
        output_sharpening: Option<crate::export_settings::OutputSharpening>,
    },
    Measure(crate::rendered::MeasureOptions),
    Job(u64),
    /// Creates a new mask on the open photo (synchronous shape or asynchronous
    /// AI selection).
    CreateMask {
        name: Option<String>,
        source: rawmakase_protocol::request::MaskSource,
    },
    /// Adds, subtracts, or intersects a component on `target.mask`.
    AddMaskComponent {
        op: rawmakase_protocol::request::MaskOp,
        source: rawmakase_protocol::request::MaskSource,
    },
    /// Inverts `target.mask`, or one component when `component` is set.
    InvertMask {
        component: Option<usize>,
    },
    /// Deletes `target.mask`, or one component when `component` is set.
    DeleteMask {
        component: Option<usize>,
    },
    /// Status of an asynchronous AI mask selection started via control.
    Selection(u64),
    /// Builds previews of the selection, as the thumbnail menu does.
    BuildPreviews(crate::catalog::preview_cache::PreviewKind),
    /// Answers once `Until` holds, or after the time given, so a client waiting
    /// for a photo or an output is woken rather than polling.
    Wait(Until, std::time::Duration),
    /// Runs an enabled extension's command, `<extension>/<command>`; answered
    /// once it is sent, not when it finishes.
    Extension(String),
}

/// What a `crop` command does to the open photo's crop rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropCommand {
    /// Set the normalized `[left, top, right, bottom]` crop rectangle in `0..=1`.
    Rect([f32; 4]),
    /// Fit the largest crop of literal width-over-height `aspect` in the frame,
    /// centered at `center` (`[0.5, 0.5]` by default) and clamped inside `0..=1`.
    Aspect {
        aspect: f64,
        center: Option<[f32; 2]>,
    },
    /// Reset the crop rectangle to `[0, 0, 1, 1]`, keeping straighten and
    /// orientation unchanged.
    Reset,
}

/// What a `wait` command waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// The photo is loaded, or no longer the one opened (another replaced it).
    Loaded(PhotoId),
    /// The output job has finished, or does not exist.
    Job(u64),
    /// The asynchronous AI mask selection has finished, or does not exist.
    Selection(u64),
}

#[derive(Clone, Debug)]
pub enum PhotoTarget {
    Name(String),
    Id(PhotoId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Undo,
    Redo,
    Rating(u8),
    Flag(i8),
    Label(u8),
    ToggleLabel(u8),
    Copy,
    Paste,
    PastePrevious,
    Sync,
    Reset,
    AutoTone,
    AutoWhiteBalance,
    CurveLinear,
    CurveMedium,
    CurveStrong,
    ExportDialog,
    ExportPrevious,
    ToggleMono,
    Treatment(bool),
    Compare,
    CameraThumbnail,
    Clipping,
    Zoom,
    Fit,
    Crop,
    Remove,
    WhiteBalance,
    Mask,
    Mixer(usize),
    Library,
    Develop,
    Loupe,
    Next,
    Previous,
    /// Hides or shows the open module's panels, as Tab, Shift+Tab and F6–F8 do.
    Panels(PanelChange),
    /// Hides or shows everything but the photo, as F does.
    Chrome,
}
impl Action {
    const NAMED: &[(&'static str, Self)] = &[
        ("undo", Self::Undo),
        ("redo", Self::Redo),
        ("rating:0", Self::Rating(0)),
        ("rating:1", Self::Rating(1)),
        ("rating:2", Self::Rating(2)),
        ("rating:3", Self::Rating(3)),
        ("rating:4", Self::Rating(4)),
        ("rating:5", Self::Rating(5)),
        ("pick", Self::Flag(1)),
        ("reject", Self::Flag(-1)),
        ("unflag", Self::Flag(0)),
        ("label:red", Self::Label(0)),
        ("label:yellow", Self::Label(1)),
        ("label:green", Self::Label(2)),
        ("label:blue", Self::Label(3)),
        ("label:purple", Self::Label(4)),
        ("label:none", Self::Label(5)),
        ("toggle_label:red", Self::ToggleLabel(0)),
        ("toggle_label:yellow", Self::ToggleLabel(1)),
        ("toggle_label:green", Self::ToggleLabel(2)),
        ("toggle_label:blue", Self::ToggleLabel(3)),
        ("toggle_label:purple", Self::ToggleLabel(4)),
        ("copy", Self::Copy),
        ("paste", Self::Paste),
        ("paste_previous", Self::PastePrevious),
        ("sync", Self::Sync),
        ("reset", Self::Reset),
        ("auto_tone", Self::AutoTone),
        ("auto_white_balance", Self::AutoWhiteBalance),
        ("curve:linear", Self::CurveLinear),
        ("curve:medium_contrast", Self::CurveMedium),
        ("curve:strong_contrast", Self::CurveStrong),
        ("export_dialog", Self::ExportDialog),
        ("export_previous", Self::ExportPrevious),
        ("toggle:bw", Self::ToggleMono),
        ("treatment:bw", Self::Treatment(true)),
        ("treatment:color", Self::Treatment(false)),
        ("compare", Self::Compare),
        ("camera_thumbnail", Self::CameraThumbnail),
        ("clipping", Self::Clipping),
        ("zoom", Self::Zoom),
        ("fit", Self::Fit),
        ("crop", Self::Crop),
        ("remove", Self::Remove),
        ("white_balance", Self::WhiteBalance),
        ("mask", Self::Mask),
        ("mixer:hue", Self::Mixer(0)),
        ("mixer:sat", Self::Mixer(1)),
        ("mixer:lum", Self::Mixer(2)),
        ("library", Self::Library),
        ("develop", Self::Develop),
        ("loupe", Self::Loupe),
        ("next", Self::Next),
        ("previous", Self::Previous),
        ("panels:sides", Self::Panels(PanelChange::Sides)),
        ("panels:all", Self::Panels(PanelChange::All)),
        (
            "panels:left",
            Self::Panels(PanelChange::Toggle(WorkspacePanel::Left)),
        ),
        (
            "panels:right",
            Self::Panels(PanelChange::Toggle(WorkspacePanel::Right)),
        ),
        (
            "panels:filmstrip",
            Self::Panels(PanelChange::Toggle(WorkspacePanel::Filmstrip)),
        ),
        (
            "panels:presets",
            Self::Panels(PanelChange::Toggle(WorkspacePanel::Presets)),
        ),
        ("chrome", Self::Chrome),
    ];
    pub fn metadata(self) -> Option<MetadataEdit> {
        Some(match self {
            Self::Rating(n) => MetadataEdit::Rating(i32::from(n)),
            Self::Flag(n) => MetadataEdit::Flag(i32::from(n)),
            Self::Label(n) => {
                MetadataEdit::Label(LABELS.get(usize::from(n)).copied().unwrap_or("").into())
            }
            Self::ToggleLabel(n) => {
                MetadataEdit::ToggleLabel(LABELS.get(usize::from(n)).copied().unwrap_or("").into())
            }
            _ => return None,
        })
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::NAMED
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, action)| *action)
    }
    pub fn name(self) -> &'static str {
        Self::NAMED
            .iter()
            .find(|(_, action)| *action == self)
            .expect("named action")
            .0
    }
    pub fn names() -> Vec<&'static str> {
        Self::NAMED.iter().map(|(name, _)| *name).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
