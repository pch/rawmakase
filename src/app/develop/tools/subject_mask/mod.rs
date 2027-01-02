//! Select Subject, Sky and Background (docs/subject-and-background-masks.md),
//! and every other mask generator an extension offers: a model finds what to
//! mask, and the result becomes a mask that edits like any other. Everything
//! here is the app's side of that: what a request captures, when its result may
//! still be applied, and what the drawer says meanwhile.
//!
//! The generators are extensions' ([`mask_generator`]); Subject, Sky and
//! Background are the bundled `rawmakase.ai-masks` extension's, whose program
//! runs the models. A request has its input rendered and its answer kept on
//! the selection thread (`worker`), so neither does pixel work on the UI
//! thread. An Object, and any generator that only takes clicks, is picked
//! in parts while its component is selected ([`Prompting`]), the clicks and
//! boxes collected with
//! [`viewer_input`](crate::app::extensions::viewer_input). Saved masks, their
//! rasters and their labels are the core's, and render whether or not the
//! extension that made them is there.
pub(in crate::app) use rawmakase_app::app::develop::tools::subject_mask::types;
mod ui;
pub(in crate::app) use rawmakase_app::app::develop::tools::subject_mask::worker;

pub(crate) use types::{Done, Failure, Generated};
pub(in crate::app) use types::{Feature, Target, feature_of};
pub(in crate::app) use ui::{Said, paint_feature_icon_scaled};
pub(in crate::app) use worker::Worker;

use crate::app::Editor;
use crate::app::extensions::mask_generator::{self, Offer};
use crate::app::extensions::viewer_input::Collector;
use crate::app::task::{Stopping, Task};
use crate::edit_session::EditSession;
use crate::model::masks::BitmapSource;
use crate::model::masks::{
    BITMAP_SAMPLING, BitmapMask, FEATURE_OBJECT, FEATURE_SKY, FEATURE_SUBJECT, MaskComponent,
    MaskGroup, MaskId, MaskOp, MaskShape,
};
use crate::model::recipe::Recipe;
use rawmakase_extensions::protocol::RemoteError;
use rawmakase_extensions::protocol::message::NeedsSetup;
use rawmakase_extensions::protocol::method::{MaskEdge, MaskGenerate, MaskGenerated};
use rawmakase_extensions::protocol::viewer::ViewerInput;
use rawmakase_extensions::shm::Returned;
use serde_json::Value;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// A request, as it was made: the generator it asks, through one of its
/// tiles or as the one a saved raster names, and what its result does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Request {
    pub(in crate::app) generator: Offer,
    pub(in crate::app) target: Target,
}

/// A selection that failed, for the drawer's card to show and try again.
#[derive(Clone, Debug)]
pub(in crate::app) struct Failed {
    pub(in crate::app) request: Request,
    pub(in crate::app) failure: Failure,
    /// What it found when it started, which must still hold for it to name
    /// the same mask.
    guard: Guard,
    /// The clicks and box it carried, which Try again sends again
    /// ([`Pending::input`]).
    input: Option<ViewerInput>,
    /// It was the open aiming's ([`Pending::aimed`]).
    aimed: bool,
    /// The parts it was to join ([`Pending::join`]), which Try again joins
    /// it to again.
    join: Option<Join>,
    /// Visible photo region when it started ([`Pending::viewport`]).
    viewport: Option<[f32; 4]>,
    /// Requested candidate index ([`Pending::candidate`]).
    candidate: Option<u8>,
    /// Requested edge refinement ([`Pending::edge`]).
    edge: Option<MaskEdge>,
}

/// What a selection, aiming, a failed selection's card or a setup found:
/// what must still hold for a result to be applied ([`Guard::holds`]), or
/// for a request kept for later to name the same component
/// ([`Guard::still_names`]). The mask a request names is its own identity
/// ([`Target`]), whatever was done to the other masks meanwhile.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Guard {
    /// The spots and red eye the model saw. Different ones select different content.
    content: u64,
    /// For a new component, which side of the target mask the operation was for.
    mask_invert: Option<bool>,
    /// For a regeneration, the component as it was when asked for.
    expected: Option<Asked>,
}
/// What tells a regenerated component from the others of its mask: how it
/// combines, whether it is inverted, and its shape. Subject and Background
/// made from one selection share their raster and differ only in the rest.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    op: MaskOp,
    invert: bool,
    shape: MaskShape,
}
impl Asked {
    fn of(c: &MaskComponent) -> Self {
        Self {
            op: c.op,
            invert: c.invert,
            shape: c.shape.clone(),
        }
    }
}
impl Guard {
    fn of(edit: &EditSession, target: Target) -> Self {
        let mask_invert = match target {
            Target::Component { mask, .. } => mask_of(edit, mask).map(|m| m.invert),
            _ => None,
        };
        let expected = match target {
            Target::Regenerate { mask, component } => {
                component_of(edit, mask, component).map(Asked::of)
            }
            _ => None,
        };
        Self {
            content: content(edit.recipe()),
            mask_invert,
            expected,
        }
    }
    fn holds(&self, edit: &EditSession, target: Target) -> bool {
        self.same_target(edit, target) && self.content == content(edit.recipe())
    }
    /// Whether a request kept for later (on a card, while aiming, during a
    /// setup) still names what it named: a new mask always does; a mask or
    /// component only while [`Guard::same_target`] holds. It runs afresh, so
    /// the spots may have changed.
    fn still_names(&self, edit: &EditSession, target: Target) -> bool {
        target == Target::NewMask || self.same_target(edit, target)
    }
    /// Whether `target` still names what it named. A new component needs the
    /// same mask and inversion. A component to regenerate must still combine,
    /// invert and have the shape as it did ([`Asked`]). The spots may have changed.
    fn same_target(&self, edit: &EditSession, target: Target) -> bool {
        match target {
            Target::NewMask => true,
            Target::Component { mask, .. } => {
                mask_of(edit, mask).is_some_and(|m| Some(m.invert) == self.mask_invert)
            }
            Target::Regenerate { mask, component } => {
                self.expected.is_some()
                    && component_of(edit, mask, component).map(Asked::of) == self.expected
            }
        }
    }
}
fn mask_of(edit: &EditSession, mask: MaskId) -> Option<&MaskGroup> {
    let index = edit.mask_index(mask)?;
    edit.recipe().masks.get(index)
}
/// Component `component` of the mask with identity `mask`, if both are there.
fn component_of(edit: &EditSession, mask: MaskId, component: usize) -> Option<&MaskComponent> {
    mask_of(edit, mask)?.components.get(component)
}
/// The bitmap raster ID of `component` in `mask`, if it is a bitmap component.
fn component_raster(edit: &EditSession, mask: MaskId, component: usize) -> Option<&str> {
    match &component_of(edit, mask, component)?.shape {
        MaskShape::Bitmap(b) => Some(b.id.as_str()),
        _ => None,
    }
}
/// Tight bounding box (`[x0, y0, x1, y1]` in `[0, 1]²` image-frame space) of
/// the selected pixels in `raster_id`, falling back to `input`'s box or click.
fn coverage_bounds(raster_id: &str, input: &ViewerInput) -> [f32; 4] {
    if let Ok(bitmap) = crate::storage::mask_assets::resolve_coverage(raster_id)
        && bitmap.width > 0
        && bitmap.height > 0
    {
        let (w, h) = (bitmap.width as usize, bitmap.height as usize);
        let scan = |threshold: u8| -> Option<[f32; 4]> {
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
            for y in 0..h {
                let row = &bitmap.data[y * w..(y + 1) * w];
                for (x, &v) in row.iter().enumerate() {
                    if v > threshold {
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x + 1);
                        y1 = y1.max(y + 1);
                    }
                }
            }
            (x1 > x0 && y1 > y0).then_some([
                x0 as f32 / w as f32,
                y0 as f32 / h as f32,
                x1 as f32 / w as f32,
                y1 as f32 / h as f32,
            ])
        };
        if let Some(bounds) = scan(127).or_else(|| scan(0)) {
            return bounds;
        }
    }
    match input {
        ViewerInput::Prompt {
            bounds: Some(b), ..
        } => [b.x0, b.y0, b.x1, b.y1],
        ViewerInput::Prompt { clicks, .. } if !clicks.is_empty() => {
            let c = clicks[0];
            [c.x, c.y, c.x, c.y]
        }
        _ => [0.5, 0.5, 0.5, 0.5],
    }
}
/// Why a request is refused when its mask or component no longer matches.
fn masks_changed(generator: &Offer) -> String {
    format!(
        "The masks changed. Start {} again from the mask you want.",
        generator.name()
    )
}
/// What the model is given besides pixels the settings do not change: spots and red
/// eye, which alter the content to select (and the content AI Remove regenerates
/// from), and Infrared Dust Removal, which heals a scan's dust before both (its
/// threshold while on; on a photo without a plane a change of it drops a result it
/// didn't affect, which is only redone).
pub(in crate::app) fn content(recipe: &Recipe) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let dust = &recipe.infrared_dust;
    let ai_dust = &recipe.film_dust;
    serde_json::to_string(&(
        &recipe.retouch,
        &recipe.red_eye,
        dust.enabled.then(|| dust.threshold().to_bits()),
        ai_dust.enabled.then(|| {
            (
                ai_dust.asset_id(),
                ai_dust.sensitivity.to_bits(),
                &ai_dust.excluded,
            )
        }),
        recipe.camera_exposure.to_bits(),
        recipe.as_rendered().ai_upscale.renders(),
        [
            crate::model::panels::Panel::SpotRemoval,
            crate::model::panels::Panel::RedEye,
        ]
        .map(|panel| recipe.panels.state(panel) == crate::model::panels::PanelState::On),
    ))
    .unwrap_or_default()
    .hash(&mut h);
    h.finish()
}

struct Pending {
    request: Request,
    guard: Guard,
    /// Started by the open picking's click or box: its result is the
    /// component that picking goes on with. A selection from a mask's menu
    /// meanwhile is not, nor a part of a picking that has since ended
    /// ([`Selection::begin_prompting`]).
    aimed: bool,
    /// The clicks and box it carried, if aiming made it, whether or not
    /// that aiming is still open: a request made by hand is never run
    /// without them ([`Resume::Aim`]).
    input: Option<ViewerInput>,
    /// For a part of [`Parts`]: the parts its result joins, whose union
    /// is the component's raster. Carried with the request, so a result
    /// joins the parts it was asked beside whether or not aiming is still
    /// open.
    join: Option<Join>,
    /// Visible photo region in `[0, 1]²` image-frame space when this request
    /// started, so zoomed-in clicks crop to the viewport and retries match.
    viewport: Option<[f32; 4]>,
    /// Requested candidate index (`0..candidates`, smallest to largest), or
    /// `None` for the generator's default choice.
    candidate: Option<u8>,
    /// Requested edge refinement settings for this pick.
    edge: Option<MaskEdge>,
    /// Whether the floating Refine Edge popover was open when this request started.
    edge_open: bool,
    /// Anchor bounds (`[x0, y0, x1, y1]` in `[0, 1]²`) preserved while
    /// switching candidates or refining edges of the same pick so the floating
    /// popup stays put.
    anchor_bounds: Option<[f32; 4]>,
    /// Rendered selection input reused when switching scopes or refining edges.
    cached_input: Option<mask_generator::CachedInput>,
    /// Control-command selection ID when started via external control / MCP.
    job_id: Option<u64>,
    /// Optional custom mask name requested via `create_mask`.
    custom_name: Option<String>,
    /// From its input rendered until its answer is kept.
    call: Call,
}

/// What a request was started under, and what it asked once sent.
struct Call {
    load: u64,
    generation: u64,
    cancel: Arc<AtomicBool>,
    /// The extension's lifecycle when it started ([`Host::mask_lifecycle`]):
    /// once it has moved (disabled, uninstalled, loaded again, crashed), the
    /// request is void in whatever phase it is.
    ///
    /// [`Host::mask_lifecycle`]: crate::app::extensions::Host::mask_lifecycle
    lifecycle: u64,
    phase: Phase,
}

/// Where a running request is.
enum Phase {
    /// Its input is being rendered on the selection worker.
    Preparing,
    /// Sent to the extension as `ticket`, asking `asked`, until its outcome
    /// arrives.
    Sent {
        ticket: u64,
        asked: Box<MaskGenerate>,
        crop: Option<crate::develop::masks::SelectionCrop>,
    },
    /// Answered: the coverage is being kept as a raster on the selection
    /// worker, then applied.
    Finishing,
}

/// What the drawer asks the user before a selection can run.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Prompt {
    /// An extension's generator answered `needs_setup`: what it needs, the
    /// guard the request was first made with, which must still hold for it to
    /// go on once set up, and what happens once it is.
    Setup {
        request: Request,
        setup: NeedsSetup,
        guard: Guard,
        then: Resume,
    },
}

/// What a request that waited for its generator's setup does once set up,
/// as the request was made: whether it carried clicks, not whether aiming
/// was open when it needed the setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Resume {
    /// Runs again, automatic as it was.
    Select,
    /// Goes back to waiting for a part of what it was for: it carried
    /// clicks, so a raster picked by hand is never found again by itself.
    Aim,
    /// Nothing: it was being aimed, and the user has left the Mask tool
    /// since. The generator is ready the next time they aim.
    Nothing,
}
impl Prompt {
    fn request(&self) -> &Request {
        match self {
            Self::Setup { request, .. } => request,
        }
    }
}

/// Picking an Object's parts on the photo: while a tile or menu waits for
/// the first click (as a gradient waits for its drag), and then for as long
/// as the component the parts make stays selected. Selecting an Object made
/// earlier picks its parts again ([`split`]). Generators that find what they
/// mask by themselves (Subject, Sky) are never picked this way: Add or
/// Subtract with Object corrects them.
/// The last Object part picked when SAM 2 offered multiple distinct scopes
/// (ordered tightest to broadest), so the user can step `<` / `>` through them
/// without re-clicking.
#[derive(Clone, Debug)]
pub(in crate::app) struct LastPick {
    /// Raster ID of the component after this pick landed, used to ignore stale
    /// state after Undo/Redo.
    pub(in crate::app) raster: String,
    pub(in crate::app) input: ViewerInput,
    pub(in crate::app) viewport: Option<[f32; 4]>,
    join: Join,
    pub(in crate::app) candidate: Option<u8>,
    pub(in crate::app) candidates: u8,
    /// Edge settings currently displayed in the floating popup (updated live
    /// while dragging sliders).
    pub(in crate::app) edge: MaskEdge,
    /// Edge settings that produced `raster`, so releasing a slider only
    /// re-runs when the value actually changed.
    pub(in crate::app) applied_edge: MaskEdge,
    /// Edge settings last asked for. A refinement that failed or was
    /// cancelled leaves `edge` unapplied; it runs again only once the user
    /// changes it (or uses Try again), never by itself on the next frame.
    pub(in crate::app) asked_edge: MaskEdge,
    /// Whether the Refine Edge popover below the scope pill is open.
    pub(in crate::app) edge_open: bool,
    /// Bounding box (`[x0, y0, x1, y1]` in `[0, 1]²`) of the picked part,
    /// anchoring the floating scope popup underneath it.
    pub(in crate::app) bounds: [f32; 4],
    /// Rendered selection input and content hash from when this pick ran, so
    /// switching scopes or tweaking Refine Edge skips re-developing the RAW photo.
    pub(in crate::app) cached_input: Option<(u64, mask_generator::CachedInput)>,
}

pub(in crate::app) struct Prompting {
    pub(in crate::app) request: Request,
    /// The mask and component selected that the picking belongs to: the
    /// component the parts make, or, until the first part, what was selected
    /// when the tile or menu began it. Selecting anything else ends it.
    at: Option<(MaskId, usize)>,
    pub(in crate::app) parts: Parts,
    /// Visible portion of the photo in `[0, 1]²` image-frame space, updated
    /// each frame by the viewport overlay so zoomed-in clicks crop to it.
    pub(in crate::app) viewport: Option<[f32; 4]>,
    /// Last part's scope choices, when the generator offered more than one.
    pub(in crate::app) last_pick: Option<LastPick>,
}
/// Picking parts, as Color Range picks colors: a click or box selects a
/// part, replacing the parts picked so far; with Shift it selects another
/// part beside them; in Deselect, or with Alt, a click or box takes out
/// what the model finds there. Each part is a prompt of its own, as one prompt
/// is one object to the model: two windows clicked in one prompt would be
/// read as the wall holding both. The parts make one component, whose
/// raster is their union, as Subject's people make one; aiming keeps each
/// part's own raster until it ends.
pub(in crate::app) struct Parts {
    /// The mask the parts are in: the one the request names, or the one its
    /// first part made.
    mask: Option<MaskId>,
    /// The component the parts made, once the first has.
    made: Option<Made>,
    /// Oldest first.
    pub(in crate::app) parts: Vec<Part>,
    /// Each set of parts this aiming has applied, by the raster of their
    /// union: Undo and Redo put a component back to one of them, and
    /// aiming goes on from the parts it was made of.
    seen: Vec<(String, Vec<Part>)>,
    /// Reads the pointer, and draws the box being dragged.
    pointer: Collector,
}
/// The component a set of parts made, as it made it.
#[derive(Clone, Copy, Debug)]
struct Made {
    component: usize,
    op: MaskOp,
    invert: bool,
}
/// One part of a selection: the raster the model drew, and whether it is
/// added or taken out.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Part {
    /// The part's own raster, unsaved and named by no edit unless it is
    /// the only part.
    raster: String,
    /// [`BitmapSource::input`] of the raster: what the model was given.
    given: String,
    /// Whether the part is taken out of the parts before it (Deselect)
    /// rather than added to them.
    remove: bool,
}
/// How a part's result joins the parts picked so far: `others` with the
/// new part at `at`, taken out of them with `remove`. A part selected
/// afresh joins none.
#[derive(Clone, Debug)]
struct Join {
    others: Vec<Part>,
    at: usize,
    remove: bool,
}
impl Join {
    /// A part selected afresh, alone.
    fn alone() -> Self {
        Self {
            others: Vec::new(),
            at: 0,
            remove: false,
        }
    }
}
impl Prompting {
    /// Waiting for the first part of what `request` makes, a new mask or a
    /// component of the mask it names, with `at` selected.
    fn parts(request: Request, at: Option<(MaskId, usize)>) -> Self {
        let mask = request.target.mask();
        Self {
            request,
            at,
            parts: Parts {
                mask,
                made: None,
                parts: Vec::new(),
                seen: Vec::new(),
                pointer: Collector::default(),
            },
            viewport: None,
            last_pick: None,
        }
    }
    /// Picking the parts of component `component` of `mask`, made by
    /// `request`'s generator, as its raster's patches ([`split`]).
    /// `held` are rasters let go of once the running selection finishes,
    /// which take memory until then ([`prune`]).
    fn editing(
        request: Request,
        mask: MaskId,
        component: usize,
        edit: &EditSession,
        held: &[String],
    ) -> Self {
        let mut prompting = Self::parts(request, Some((mask, component)));
        if let Some(c) = component_of(edit, mask, component) {
            prompting.parts.made = Some(Made {
                component,
                op: c.op,
                invert: c.invert,
            });
        }
        prune(
            &mut prompting.parts,
            &prompting.request.generator.provenance,
            edit,
            held,
        );
        prompting
    }
}
impl Parts {
    /// Every raster aiming made for a part alone, which nothing else names:
    /// a union, or a part that was a union by itself, may be in the edit
    /// or its History.
    fn own_rasters(&self) -> Vec<String> {
        let unions: std::collections::HashSet<&str> =
            self.seen.iter().map(|(id, _)| id.as_str()).collect();
        let mut own: Vec<String> = (self.parts.iter())
            .chain(self.seen.iter().flat_map(|(_, parts)| parts))
            .map(|p| p.raster.clone())
            .filter(|id| !unions.contains(id.as_str()))
            .collect();
        own.sort_unstable();
        own.dedup();
        own
    }
}
/// The patches of a `w` by `h` coverage: each set of selected pixels apart
/// from the others, pixels touching on an edge or a corner being one, with
/// its pixels' indices and its extent in pixels, in the order they start.
fn patches(data: &[u8], w: usize, h: usize) -> Vec<(Vec<usize>, [usize; 4])> {
    let mut label = vec![false; w * h];
    let mut patches = Vec::new();
    for start in 0..w * h {
        if data[start] == 0 || label[start] {
            continue;
        }
        label[start] = true;
        let (mut pixels, mut stack) = (Vec::new(), vec![start]);
        let mut extent = [w, h, 0, 0];
        while let Some(i) = stack.pop() {
            pixels.push(i);
            let (x, y) = (i % w, i / w);
            extent = [
                extent[0].min(x),
                extent[1].min(y),
                extent[2].max(x + 1),
                extent[3].max(y + 1),
            ];
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let j = ny * w + nx;
                    if data[j] != 0 && !label[j] {
                        label[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        patches.push((pixels, extent));
    }
    patches
}
/// Morphological dilation or erosion of a `w` by `h` binary mask with a
/// `(2r + 1)²` square structuring element, clamped at the image borders.
fn morph_mask(src: &[bool], w: usize, h: usize, r: usize, erode: bool) -> Vec<bool> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![false; w * h];
    let mut prefix = vec![0usize; w + 1];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        prefix[0] = 0;
        for x in 0..w {
            prefix[x + 1] = prefix[x] + usize::from(row[x]);
        }
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
            let sum = prefix[b] - prefix[a];
            tmp[y * w + x] = if erode { sum == b - a } else { sum > 0 };
        }
    }
    let mut out = vec![false; w * h];
    let mut col_prefix = vec![0usize; h + 1];
    for x in 0..w {
        col_prefix[0] = 0;
        for y in 0..h {
            col_prefix[y + 1] = col_prefix[y] + usize::from(tmp[y * w + x]);
        }
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
            let sum = col_prefix[b] - col_prefix[a];
            out[y * w + x] = if erode { sum == b - a } else { sum > 0 };
        }
    }
    out
}

/// Takes `removed` out of `data`, then cleans up two kinds of stray edge
/// remnants left because the model never draws the exact same edge twice:
/// 1. thin attached fringes along the outside of `removed` (e.g. a sleeve's
///    outer rim still connected to the torso), stripped via a localized
///    morphological opening restricted to a narrow band around `removed`;
/// 2. disconnected remnant patches under a tenth of the original patch (e.g. a
///    cow deselected after it was selected).
fn take_out(data: &mut [u8], removed: &[u8], w: usize, h: usize) {
    let before = patches(data, w, h);
    let mut was = vec![0usize; w * h];
    for (pixels, _) in &before {
        for &i in pixels {
            was[i] = pixels.len();
        }
    }
    for (d, r) in data.iter_mut().zip(removed) {
        *d = (u16::from(*d) * (255 - u16::from(*r)) / 255) as u8;
    }
    let r = (w.max(h) / 160).min(18);
    if r > 0 {
        // Threshold solid coverage (> 64) rather than > 0 so faint soft-edge
        // subtraction residue doesn't artificially widen a thin fringe past 2r.
        let removed_bin: Vec<bool> = removed.iter().map(|&v| v > 64).collect();
        let near_removed = morph_mask(&removed_bin, w, h, r + 4, false);
        let remaining: Vec<bool> = data.iter().map(|&v| v > 64).collect();
        let eroded = morph_mask(&remaining, w, h, r, true);
        let core = morph_mask(&eroded, w, h, r, false);
        for i in 0..w * h {
            if near_removed[i] && !core[i] {
                data[i] = 0;
            }
        }
    }
    for (pixels, _) in patches(data, w, h) {
        if pixels.len() * 10 < was[pixels[0]] {
            for i in pixels {
                data[i] = 0;
            }
        }
    }
}
/// Most parts a raster is split into; its smaller patches stay as one part
/// that is kept, but not picked again.
const MAX_PARTS: usize = 32;
/// The parts of raster `id`: each patch of it apart from the others (pixels
/// touching on an edge or a corner are one patch), largest first, with its
/// own raster. Patches under a ten-thousandth of the raster, and those past
/// [`MAX_PARTS`] or past what the memory allows, are grouped into one part:
/// they stay in the union until a click replaces every part. Their union is
/// the raster itself.
///
/// Each part is a raster the size of the whole, kept unsaved while the
/// picking goes on, so the parts together take at most half of `free`, the
/// bytes left of [`EDIT_BYTES`](crate::storage::mask_assets::EDIT_BYTES):
/// the other half leaves room for the parts picked next. With no room for a
/// part beside the rest, the raster is one part by itself, which takes
/// nothing more.
fn split(id: &str, free: usize) -> Vec<Part> {
    let Ok(raster) = crate::storage::mask_assets::resolve_coverage(id) else {
        return Vec::new();
    };
    let (w, h) = (raster.width as usize, raster.height as usize);
    let data = &raster.data;
    let mut patches = patches(data, w, h);
    patches.sort_by_key(|(pixels, _)| std::cmp::Reverse(pixels.len()));
    let least = (w * h / 10_000).max(1);
    // Room for this many rasters, one of them the grouped rest.
    let room = free / 2 / (w * h).max(1);
    if room < 2 {
        return vec![Part {
            raster: id.to_owned(),
            given: format!("{id}/rest"),
            remove: false,
        }];
    }
    let picked = patches
        .iter()
        .take(MAX_PARTS.min(room.saturating_sub(1)))
        .take_while(|(pixels, _)| pixels.len() >= least)
        .count();
    let keep = |pixels: &mut dyn Iterator<Item = &usize>| {
        let mut own = vec![0u8; w * h];
        for &i in pixels {
            own[i] = data[i];
        }
        crate::storage::mask_assets::register(crate::storage::bitmaps::Bitmap {
            width: raster.width,
            height: raster.height,
            channels: 1,
            depth: 1,
            data: own,
        })
        .ok()
    };
    let mut parts = Vec::new();
    for (n, (pixels, _)) in patches[..picked].iter().enumerate() {
        let Some(raster) = keep(&mut pixels.iter()) else {
            return Vec::new();
        };
        parts.push(Part {
            raster,
            given: format!("{id}/{n}"),
            remove: false,
        });
    }
    if picked < patches.len() {
        let Some(raster) = keep(&mut patches[picked..].iter().flat_map(|(p, _)| p)) else {
            return Vec::new();
        };
        parts.push(Part {
            raster,
            given: format!("{id}/rest"),
            remove: false,
        });
    }
    parts
}
/// What `parts` select together, oldest first: each part's raster added to
/// those before it, or taken out of them ([`take_out`]); kept as an unsaved
/// raster: its ID, size and provenance, which records what each part's
/// model was given, plus whether the combined raster is all-zero.
fn union(parts: &[Part], source: &BitmapSource) -> Result<(Generated, bool), String> {
    let rasters = parts
        .iter()
        .map(|p| crate::storage::mask_assets::resolve_coverage(&p.raster))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("A part's selection is gone: {e}"))?;
    let (width, height) = rasters
        .iter()
        .max_by_key(|r| u64::from(r.width) * u64::from(r.height))
        .map(|r| (r.width, r.height))
        .expect("union called with at least one part");
    let mut data = vec![0u8; width as usize * height as usize];
    for (p, r) in parts.iter().zip(&rasters) {
        let resampled;
        let pixels: &[u8] = if (r.width, r.height) == (width, height) {
            &r.data
        } else {
            resampled =
                crate::develop::masks::resample_coverage(r.width, r.height, &r.data, width, height);
            &resampled
        };
        if p.remove {
            take_out(&mut data, pixels, width as usize, height as usize);
        } else {
            for (d, v) in data.iter_mut().zip(pixels) {
                *d = (*d).max(*v);
            }
        }
    }
    let empty = data.iter().all(|v| *v == 0);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in parts {
        (&p.given, p.remove).hash(&mut h);
    }
    let source = BitmapSource {
        input: format!("{:016x}", h.finish()),
        ..source.clone()
    };
    let id = crate::storage::mask_assets::register(crate::storage::bitmaps::Bitmap {
        width,
        height,
        channels: 1,
        depth: 1,
        data,
    })
    .map_err(|e| format!("{e:#}"))?;
    Ok((
        Generated {
            id,
            width,
            height,
            source,
            candidate: None,
            candidates: None,
        },
        empty,
    ))
}
/// What a part's click or box does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    /// Selects another part, beside the others (Shift).
    Another,
    /// Selects a part afresh, in place of every part so far.
    Replace,
    /// Takes what the model finds out of the parts so far (Deselect).
    Remove,
}
/// Goes on from what the parts' component is now: after Undo or Redo, the
/// parts it was made of; a raster it has not seen (an Object selected again,
/// or changed otherwise), the raster's own patches ([`split`]). Once the
/// component is no Object's raster combined as it made it, none, and once
/// the mask is gone, the next part makes a new one.
///
/// `held` are other rasters still in memory (those set aside while a
/// selection runs), which a split leaves room for.
fn prune(parts: &mut Parts, feature: &str, edit: &EditSession, held: &[String]) {
    let Some(mask) = parts.mask.filter(|&m| edit.mask_index(m).is_some()) else {
        parts.mask = None;
        parts.made = None;
        parts.parts.clear();
        return;
    };
    let now = parts.made.and_then(|made| {
        let c = component_of(edit, mask, made.component)?;
        match &c.shape {
            MaskShape::Bitmap(b)
                if c.op == made.op
                    && c.invert == made.invert
                    && b.source.as_ref().is_some_and(|s| s.feature == feature) =>
            {
                Some(&b.id)
            }
            _ => None,
        }
    });
    let Some(id) = now else {
        parts.made = None;
        parts.parts.clear();
        return;
    };
    match parts.seen.iter().rev().find(|(u, _)| u == id) {
        Some((_, was)) => parts.parts = was.clone(),
        None => {
            // What the edit, its History, this picking's parts and the
            // rasters set aside hold already: a split may take half of what
            // is left.
            let history = edit.history().saved(edit.recipe());
            let saved = history.mask_asset_ids();
            let own = parts.own_rasters();
            let used = crate::storage::mask_assets::decoded_bytes(
                (edit.recipe().mask_asset_ids())
                    .chain(saved.iter().copied())
                    .chain(own.iter().map(String::as_str))
                    .chain(held.iter().map(String::as_str)),
            );
            let free = crate::storage::mask_assets::EDIT_BYTES.saturating_sub(used);
            parts.parts = split(id, free);
            parts.seen.push((id.clone(), parts.parts.clone()));
        }
    }
}
#[derive(Default)]
pub(in crate::app) struct Selection {
    /// Waiting for clicks on the photo.
    pub(in crate::app) prompting: Option<Prompting>,
    /// Whether a click or box on an Object takes out what the model finds
    /// rather than selecting it (Deselect; Alt for the moment of a click).
    pub(in crate::app) deselect: bool,
    /// The running selection's generation; a newer request or a new photo supersedes.
    task: Task,
    pending: Option<Pending>,
    /// What the last attempt ended in, for the drawer, until the next.
    failure: Option<Failed>,
    prompt: Option<Prompt>,
    worker: worker::Worker,
    /// Rasters of results not taken while another selection was running, to let go of
    /// once it has finished unless it took the same one.
    deferred: Vec<String>,
    /// Extensions' requests given up on, by extension and ticket, for the host
    /// to cancel at its next poll.
    withdrawn: Vec<(String, u64)>,
    /// [`MaskTool::exits`] as aiming last saw it: once it has moved,
    /// Masking was left since, and aiming begun before ended with it.
    ///
    /// [`MaskTool::exits`]: crate::app::develop::tools::mask_tool::MaskTool::exits
    masking_exits: u64,
    /// Monotonic session-scoped counter for control-initiated AI selections.
    next_job_id: u64,
    /// Bounded history (latest 32) of control-initiated AI selections.
    jobs: std::collections::BTreeMap<u64, crate::app::shell::commands::reply::SelectionState>,
}

const MAX_SELECTION_JOBS: usize = 32;

impl Selection {
    /// Whether a selection is running.
    pub(in crate::app) fn running(&self) -> Option<&Request> {
        self.pending.as_ref().map(|p| &p.request)
    }
    /// Status of control-initiated AI selection `id`.
    pub(in crate::app) fn job_state(
        &self,
        id: u64,
    ) -> crate::app::shell::commands::Result<crate::app::shell::commands::reply::SelectionState>
    {
        self.jobs.get(&id).cloned().ok_or_else(|| {
            crate::app::shell::commands::Error::new(
                "unknown_selection",
                "The mask selection does not exist or has expired",
            )
        })
    }
    /// Whether control-initiated AI selection `id` has finished (completed,
    /// failed, or unknown).
    pub(in crate::app) fn job_finished(&self, id: u64) -> bool {
        self.jobs.get(&id).is_none_or(|s| s.status != "running")
    }
    fn begin_job(&mut self) -> u64 {
        self.next_job_id += 1;
        let id = self.next_job_id;
        self.jobs.insert(
            id,
            crate::app::shell::commands::reply::SelectionState {
                selection_id: id,
                status: "running",
                mask: None,
                component: None,
                generation: None,
                revision: None,
                code: None,
                error: None,
            },
        );
        while self.jobs.len() > MAX_SELECTION_JOBS {
            if let Some(oldest) = self.jobs.keys().next().copied() {
                self.jobs.remove(&oldest);
            } else {
                break;
            }
        }
        id
    }
    fn complete_job(
        &mut self,
        id: Option<u64>,
        mask: usize,
        component: usize,
        generation: u64,
        revision: u64,
    ) {
        if let Some(id) = id
            && let Some(job) = self.jobs.get_mut(&id)
            && job.status == "running"
        {
            job.status = "completed";
            job.mask = Some(mask);
            job.component = Some(component);
            job.generation = Some(generation);
            job.revision = Some(revision);
        }
    }
    fn fail_job(&mut self, id: Option<u64>, code: &'static str, error: impl Into<String>) {
        if let Some(id) = id
            && let Some(job) = self.jobs.get_mut(&id)
            && job.status == "running"
        {
            job.status = "failed";
            job.code = Some(code);
            job.error = Some(error.into());
        }
    }
    /// Whether the running selection is a scope switch or edge refinement on
    /// the active pick (rather than a fresh click or box).
    pub(in crate::app) fn is_refining_pick(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.aimed && p.anchor_bounds.is_some())
    }
    /// Stops the running selection, whatever it is for (a new photo, Cancel).
    /// A request in flight is withdrawn: its answer can't apply any more, and
    /// the host cancels it at the program.
    pub(in crate::app) fn cancel(&mut self) {
        self.cancel_with("cancelled", "Selection was cancelled");
    }
    fn cancel_with(&mut self, code: &'static str, error: impl Into<String>) {
        self.task.invalidate();
        if let Some(pending) = self.pending.take() {
            if let Phase::Sent { ticket, .. } = pending.call.phase {
                self.withdrawn
                    .push((pending.request.generator.extension, ticket));
            }
            self.fail_job(pending.job_id, code, error);
        }
        // Discard any queued unsubmitted Refine Edge change so cancelling an
        // active refinement does not immediately submit another on the next draw.
        if let Some(pick) = self.prompting.as_mut().and_then(|p| p.last_pick.as_mut()) {
            pick.edge = pick.applied_edge;
            pick.asked_edge = pick.applied_edge;
        }
    }
    /// The extensions' requests to cancel at the program.
    pub(in crate::app) fn take_withdrawn(&mut self) -> Vec<(String, u64)> {
        std::mem::take(&mut self.withdrawn)
    }
    /// Starts picking parts as `prompting` says. A part of an earlier
    /// picking still running is not this one's: its result is applied, but
    /// joins none of this one's parts.
    fn begin_prompting(&mut self, prompting: Prompting) {
        if let Some(pending) = &mut self.pending {
            pending.aimed = false;
        }
        self.end_prompting();
        self.prompting = Some(prompting);
    }
    /// Stops picking parts (another component selected, Escape before the
    /// first part, a new photo). The parts' own rasters are let go of once
    /// no selection runs ([`Editor::settle_deferred`]); a part's result still
    /// running joins the parts as they were asked.
    pub(in crate::app) fn end_prompting(&mut self) {
        if let Some(prompting) = self.prompting.take() {
            self.deferred.extend(prompting.parts.own_rasters());
            if let Some(last) = prompting.last_pick {
                self.deferred
                    .extend(last.join.others.into_iter().map(|p| p.raster));
            }
        }
    }
    /// Cancel or Escape while a tile or menu waits for the first part: the
    /// waiting ends, and with it what its last part failed with.
    pub(in crate::app) fn cancel_waiting(&mut self) {
        self.end_prompting();
        self.failure = None;
    }
    /// Whether a tile or menu waits for the first part on the photo.
    pub(in crate::app) fn waits_for_a_part(&self) -> bool {
        self.prompting
            .as_ref()
            .is_some_and(|p| p.parts.made.is_none())
    }
    /// Whether a part for `mask` is being found, picked on the photo, or waits
    /// for its generator's setup.
    pub(in crate::app) fn waits_to_add_to(&self, mask: MaskId) -> bool {
        let adds =
            |r: &Request| matches!(r.target, Target::Component { mask: id, .. } if id == mask);
        self.running().is_some_and(adds)
            || self.prompting.as_ref().is_some_and(|p| adds(&p.request))
            || matches!(&self.prompt, Some(Prompt::Setup { request, .. }) if adds(request))
    }
    /// The photo changed: nothing asked for the previous one applies.
    pub(in crate::app) fn clear_document(&mut self) {
        self.cancel_with("stale_target", "The photo changed while selecting");
        self.end_prompting();
        self.failure = None;
        self.prompt = None;
    }
    /// The catalog changed.
    pub(in crate::app) fn clear_catalog(&mut self) {
        self.clear_document();
    }
    /// Threads to wait for when quitting: the selection thread is handed to the
    /// shared deadline, never joined without one. The programs that run the
    /// models are the extension host's to stop.
    pub(in crate::app) fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        self.end_prompting();
        vec![self.worker.stop()]
    }
}

impl Editor {
    /// Why Subject and Background cannot be made now, for the drawer to say.
    pub(in crate::app) fn selection_unavailable(&self) -> Option<&'static str> {
        if self.core.library.is_none() || self.core.document.catalog_photo.is_none() {
            return Some("Add this photo to a catalog to use AI masks");
        }
        // Masks already made keep rendering, but none is made from an editable
        // preview.
        if self.core.document.opened_from_copy() {
            return Some("Connect the original to use AI masks");
        }
        if self.core.document.full().is_none() {
            return Some("Available once the photo has finished developing");
        }
        if self.core.document.edit.save_state().is_protected() {
            return Some("This edit is protected and cannot be changed here");
        }
        None
    }
    /// Starts a new AI selection mask for `feature` from a keyboard shortcut,
    /// opening Masking first and warning if the generator is unavailable or busy.
    pub(in crate::app) fn request_feature_selection(&mut self, feature: Feature) {
        self.view.set_tool(crate::app::develop::state::Tool::Mask);
        self.view.masking.end_pending_drag();
        self.view.masking.drop_light_pick(&self.context);
        if self.selection.running().is_some() {
            self.core.messages.warn("Another selection is running");
            return;
        }
        if self.selection.prompt.is_some() {
            self.core
                .messages
                .warn("Set up or dismiss the selection above first");
            return;
        }
        if let Some(why) = self.selection_unavailable() {
            self.core.messages.warn(why);
            return;
        }
        let tile = self
            .core
            .extensions
            .mask_tiles()
            .into_iter()
            .find(|(offer, _)| offer.feature() == Some(feature));
        match tile {
            Some((_, Some(why))) => self.core.messages.warn(why),
            Some((generator, None)) => self.request_selection(Request {
                generator,
                target: Target::NewMask,
            }),
            None => self
                .core
                .messages
                .warn("Enable AI Masks in Preferences > Extensions to use this mask"),
        }
    }
    /// Starts an AI selection mask (Subject, Sky, or Background) for an
    /// external control / MCP command, returning its tracked `selection_id`.
    pub(in crate::app) fn start_control_selection(
        &mut self,
        feature: Feature,
        target: Target,
        custom_name: Option<String>,
    ) -> crate::app::shell::commands::Result<u64> {
        use crate::app::shell::commands::Error;
        if self.selection.running().is_some() {
            return Err(Error::new("busy", "Another selection is running"));
        }
        if self.selection.prompt.is_some() {
            return Err(Error::new(
                "busy",
                "Set up or dismiss the selection prompt first",
            ));
        }
        if self.core.library.is_none() || self.core.document.catalog_photo.is_none() {
            return Err(Error::new(
                "no_catalog",
                "Add this photo to a catalog to use AI masks",
            ));
        }
        if self.core.document.opened_from_copy() {
            return Err(Error::new(
                "not_editable",
                "Connect the original to use AI masks",
            ));
        }
        if self.core.document.full().is_none() {
            return Err(Error::new(
                "not_ready",
                "Available once the photo has finished developing",
            ));
        }
        if self.core.document.edit.save_state().is_protected() {
            return Err(Error::new(
                "protected",
                "This edit is protected and cannot be changed here",
            ));
        }
        let tile = self
            .core
            .extensions
            .mask_tiles()
            .into_iter()
            .find(|(offer, _)| offer.feature() == Some(feature));
        let generator = match tile {
            Some((_, Some(why))) => return Err(Error::new("extension_unavailable", why)),
            Some((generator, None)) => generator,
            None => {
                return Err(Error::new(
                    "extension_unavailable",
                    "Enable AI Masks in Preferences > Extensions to use this mask",
                ));
            }
        };
        if let Err(why) = self.core.extensions.mask_ready(&generator) {
            return Err(Error::new("extension_unavailable", why));
        }
        let request = Request { generator, target };
        if let Err(why) = self.room_for(&request) {
            return Err(Error::new("limit_reached", why));
        }
        if self
            .core
            .extensions
            .mask_ledger(&request.generator.extension)
            .is_none()
            || self
                .core
                .extensions
                .mask_lifecycle(&request.generator.extension)
                .is_none()
        {
            return Err(Error::new(
                "extension_unavailable",
                format!("{} isn't installed", request.generator.extension),
            ));
        }
        self.ensure_aspect_read();
        self.selection.prompt = None;
        self.selection.failure = None;
        let job_id = self.selection.begin_job();
        self.start_selection_full(
            request,
            None,
            false,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            Some(job_id),
            custom_name,
        );
        if self.selection.pending.is_none() {
            self.selection.fail_job(
                Some(job_id),
                "selection_failed",
                "Could not start selection",
            );
            return Err(Error::new("selection_failed", "Could not start selection"));
        }
        Ok(job_id)
    }
    /// Starts a selection, or asks what it needs first: an extension that can
    /// run. What its generator needs set up it says when asked.
    pub(in crate::app) fn request_selection(&mut self, request: Request) {
        // The frame that shows what a click did comes after it: ask for one.
        self.core.wake_now();
        if self.refused(&request) {
            return;
        }
        // A generator that only aims is aimed with.
        if !request.generator.takes_none() {
            self.begin_aiming(request);
            return;
        }
        self.selection.prompt = None;
        self.selection.failure = None;
        // The models find the subject and the sky by themselves.
        self.start_selection(request, None, false, None, None, None, None, None, false);
    }
    /// Whether `request` can't run now, saying why: one is running, the
    /// photo can't take a selection, the masks have no room for it (asked
    /// before aiming too, so a full photo is not aimed at) or its extension
    /// can't run.
    fn refused(&mut self, request: &Request) -> bool {
        // A second click on a tile while its selection runs is not another request.
        if self.selection.pending.is_some() {
            return true;
        }
        let why = match self.selection_unavailable() {
            Some(why) => Some(why.to_owned()),
            None => self
                .room_for(request)
                .and_then(|()| self.core.extensions.mask_ready(&request.generator))
                .err(),
        };
        match why {
            Some(why) => {
                self.core.messages.warn(why);
                true
            }
            None => false,
        }
    }
    /// Whether the masks have room for what `request` adds (another mask, or
    /// another component of the mask it names) and still have the mask or
    /// component it names. `Err` is the sentence to show.
    fn room_for(&self, request: &Request) -> Result<(), String> {
        let edit = &self.core.document.edit;
        let masks = &edit.recipe().masks;
        // A mask or component that is gone was deleted since the request
        // was made, as a failed selection's card keeps it: the photo may
        // well have room.
        let changed = || masks_changed(&request.generator);
        match request.target {
            Target::NewMask => {
                crate::model::masks::room_for_another(masks).map_err(|f| f.message())
            }
            Target::Component { mask, .. } => match edit.mask_index(mask) {
                Some(m) => masks[m].room_for_another().map_err(|f| f.message()),
                None => Err(changed()),
            },
            // Only a raster is made again; another shape there is another
            // component than the one asked for.
            Target::Regenerate { mask, component } => component_of(edit, mask, component)
                .filter(|c| matches!(c.shape, MaskShape::Bitmap(_)))
                .map(|_| ())
                .ok_or_else(changed),
        }
    }
    /// The failed request on the drawer's card, to try again. When the mask
    /// it names is gone since (deleted, undone away), or the component it
    /// regenerates changed, the card goes and the user is asked to choose
    /// again.
    pub(in crate::app) fn take_failed_request(&mut self) -> Option<Request> {
        let failed = self.selection.failure.as_ref()?;
        let request = &failed.request;
        if !failed
            .guard
            .still_names(&self.core.document.edit, request.target)
        {
            let why = masks_changed(&request.generator);
            // The open aiming's own request names what aiming does: every
            // click would be refused the same way.
            if failed.aimed {
                self.selection.end_prompting();
            }
            self.selection.failure = None;
            self.core.messages.warn(why);
            return None;
        }
        Some(request.clone())
    }
    /// Try again, on the drawer's card: runs the request that failed again,
    /// as it was made. An automatic one runs by itself; a part runs with its
    /// clicks and box, joined to the parts it was asked beside, as the open
    /// picking's own when it was that picking's, so a raster picked by hand
    /// is never found again by itself.
    pub(in crate::app) fn retry_failed_selection(&mut self) {
        let Some(request) = self.take_failed_request() else {
            return;
        };
        let Some(Failed {
            input,
            aimed,
            join,
            viewport,
            candidate,
            edge,
            ..
        }) = self.selection.failure.take()
        else {
            return;
        };
        match input {
            None => self.request_selection(request),
            Some(input) => {
                self.core.wake_now();
                if !self.refused(&request) {
                    let aimed = aimed && self.selection.prompting.is_some();
                    // A part joins the parts it was asked beside again.
                    self.start_selection(
                        request,
                        Some(input),
                        aimed,
                        join,
                        viewport,
                        candidate,
                        edge,
                        None,
                        false,
                    );
                }
            }
        }
    }
    /// Whether `generator` can be aimed with now: it takes clicks, and its
    /// extension can run. What its models need it says at the first click.
    fn can_aim(&self, generator: &Offer) -> bool {
        generator.takes_prompt() && self.core.extensions.mask_ready(generator).is_ok()
    }
    /// Waits for the first part of what `request` makes on the photo: a new
    /// mask, or a component of the mask it names. A photo or a mask with no
    /// room for it starts no waiting, whether a tile, a menu or a finished
    /// setup begins it: each click would be refused.
    ///
    /// One that can't be aimed with now runs by itself if its generator
    /// can, as [`Self::request_selection`] runs it; any other is refused
    /// here, with [`Self::refused`]'s reason when it has one (a generator
    /// taking neither input, which no manifest declares, has none).
    /// [`Self::request_selection`] sends here only a generator that can't
    /// run by itself, so neither sends a request back to the other. A
    /// component already made is picked by selecting it
    /// ([`Self::follow_selected_object`]).
    pub(in crate::app) fn begin_aiming(&mut self, request: Request) {
        self.core.wake_now();
        if self.selection_unavailable().is_some() || !self.can_aim(&request.generator) {
            if request.generator.takes_none() {
                self.request_selection(request);
            } else {
                self.refused(&request);
            }
            return;
        }
        if let Err(why) = self.room_for(&request) {
            self.core.messages.warn(why);
            return;
        }
        self.selection.failure = None;
        // What an earlier stay in Masking left goes first: this aiming is
        // this stay's.
        self.end_aiming_off_mask();
        self.view.set_tool(crate::app::develop::state::Tool::Mask);
        if let Target::Regenerate { mask, component } = request.target {
            if let Some(m) = self.core.document.edit.mask_index(mask) {
                self.select_mask(Some(m), Some(component));
            }
            return;
        }
        // A shape waiting to be drawn gives way to it.
        self.view.masking.drop_waiting(&self.context);
        let hint = request.generator.aim_hint();
        let at = self.selected_object_at();
        self.selection
            .begin_prompting(Prompting::parts(request, at));
        self.core.messages.note(hint);
    }
    /// The selected mask and component, by the mask's identity.
    fn selected_object_at(&mut self) -> Option<(MaskId, usize)> {
        let (m, c) = self.selected_component()?;
        Some((self.core.document.edit.mask_id(m)?, c))
    }
    /// Picks the parts of the component selected while it is a raster of a
    /// generator that only takes clicks (Object): from the first pass it is
    /// selected in Masking, the photo takes clicks and boxes for it. Picking
    /// ends once anything else is selected, a shape waits to be drawn, or
    /// Masking closes. Runs every pass, with [`Self::end_aiming_off_mask`].
    fn follow_selected_object(&mut self) {
        let at = self.selected_object_at();
        if self.shape_waits() {
            self.selection.end_prompting();
            return;
        }
        match &mut self.selection.prompting {
            // The parts drawn follow Undo and Redo at once, not at the next
            // click.
            Some(p) if p.at == at => {
                let had_made = p.parts.made.is_some();
                prune(
                    &mut p.parts,
                    &p.request.generator.provenance,
                    &self.core.document.edit,
                    &self.selection.deferred,
                );
                if had_made && p.parts.made.is_none() {
                    self.selection.end_prompting();
                } else {
                    return;
                }
            }
            Some(_) => self.selection.end_prompting(),
            None => {}
        }
        if self.view.tool() != crate::app::develop::state::Tool::Mask
            || self.selection_unavailable().is_some()
        {
            return;
        }
        let Some((mask, component)) = at else {
            return;
        };
        let Some(MaskComponent {
            shape: MaskShape::Bitmap(b),
            invert,
            ..
        }) = component_of(&self.core.document.edit, mask, component)
        else {
            return;
        };
        let Ok(generator) = self.raster_generator(b, *invert) else {
            return;
        };
        if generator.takes_none() || !self.can_aim(&generator) {
            return;
        }
        let request = Request {
            generator,
            target: Target::Regenerate { mask, component },
        };
        // The picking before lets go of its parts first, so a split of
        // this Object leaves room for them while they are still held.
        if let Some(pending) = &mut self.selection.pending {
            pending.aimed = false;
        }
        self.selection.end_prompting();
        let prompting = Prompting::editing(
            request,
            mask,
            component,
            &self.core.document.edit,
            &self.selection.deferred,
        );
        self.selection.begin_prompting(prompting);
    }
    /// Aiming belongs to one stay in Masking: once Develop switches to
    /// another tool (Crop, a key, a panel's tool, Done), aiming has ended,
    /// and going back to Mask doesn't take up the old clicks again, even
    /// when Masking is open again before this runs. Runs every pass, and
    /// again before aiming begins and before Masking's keys, panel and
    /// photo read it, as Masking may have been left and opened again
    /// earlier in the same pass (two keys, or a key and the rail). Aiming
    /// that waits for its generator's setup ends the same way: the download
    /// goes on, but once it is done aiming doesn't start again over the
    /// tool the user switched to. Then picking follows what is selected
    /// ([`Self::follow_selected_object`]).
    pub(in crate::app) fn end_aiming_off_mask(&mut self) {
        if self.masking_left_since_aiming() {
            self.selection.masking_exits = self.view.masking.exits();
            self.selection.end_prompting();
            if let Some(Prompt::Setup { then, .. }) = &mut self.selection.prompt
                && *then == Resume::Aim
            {
                *then = Resume::Nothing;
            }
        }
        self.follow_selected_object();
    }
    /// Whether aiming begun now would not be the aiming already open (or
    /// waiting for a setup): Mask isn't the tool, or Masking was left
    /// since that aiming began.
    fn masking_left_since_aiming(&self) -> bool {
        self.view.tool() != crate::app::develop::state::Tool::Mask
            || self.view.masking.exits() != self.selection.masking_exits
    }
    /// The generator a generated component's raster came from, by the
    /// provenance it saved: Subject, Sky and Background (an inverted Subject)
    /// are the bundled AI masks extension's, as are rasters that saved none,
    /// which only Select Subject made. `Err` says why that one can't run now
    /// (its extension disabled, Failed or missing); the mask renders all the
    /// same.
    pub(in crate::app) fn raster_generator(
        &self,
        b: &BitmapMask,
        invert: bool,
    ) -> Result<Offer, String> {
        let provenance = b
            .source
            .as_ref()
            .map_or(FEATURE_SUBJECT, |s| s.feature.as_str());
        self.core.extensions.mask_generator(provenance, invert)
    }
    /// Where a third-party extension's raster came from, for the component
    /// settings: built-in Subject, Sky, Background and Object masks are
    /// already identified by the card header, so they need no extra line.
    pub(in crate::app) fn raster_source_text(&self, b: &BitmapMask) -> Option<String> {
        match b.source.as_ref().map(|s| s.feature.as_str()) {
            None | Some(FEATURE_SUBJECT | FEATURE_SKY | FEATURE_OBJECT) => None,
            Some(provenance) => Some(self.core.extensions.mask_source_text(provenance)),
        }
    }
    /// A click on the photo while picking parts: with `positive`, it selects
    /// a part afresh, replacing the parts so far; an Alt-click, or any click
    /// in Deselect, takes out what the model finds there.
    pub(in crate::app) fn prompt_click(&mut self, at: [f32; 2], positive: bool) {
        self.aim_click(
            at,
            Self::pick_for(positive && !self.selection.deselect, false),
        );
    }
    /// A Shift-click while picking parts: another part, joined to the others.
    pub(in crate::app) fn add_part_click(&mut self, at: [f32; 2]) {
        self.aim_click(at, Self::pick_for(!self.selection.deselect, true));
    }
    /// A box dragged on the photo while picking parts (image space corners):
    /// a part afresh, replacing the parts so far.
    pub(in crate::app) fn prompt_box(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.aim_box(a, b, Self::pick_for(!self.selection.deselect, false));
    }
    /// A box Shift-dragged while picking parts: another part.
    pub(in crate::app) fn add_part_box(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.aim_box(a, b, Self::pick_for(!self.selection.deselect, true));
    }
    /// A box Alt-dragged while picking parts: takes out what the model finds
    /// in it.
    pub(in crate::app) fn deselect_box(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.aim_box(a, b, Pick::Remove);
    }
    /// What a gesture does: selects (afresh, or `another` with Shift), or
    /// takes out.
    fn pick_for(select: bool, another: bool) -> Pick {
        match (select, another) {
            (false, _) => Pick::Remove,
            (true, true) => Pick::Another,
            (true, false) => Pick::Replace,
        }
    }
    fn aim_click(&mut self, at: [f32; 2], pick: Pick) {
        self.core.wake_now();
        if self.selection.pending.is_some() {
            return;
        }
        let edit = &self.core.document.edit;
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        prune(
            &mut p.parts,
            &p.request.generator.provenance,
            edit,
            &self.selection.deferred,
        );
        let mut input = Collector::default();
        if input.click(at, true, || None) {
            self.run_part(pick, input);
        }
    }
    fn aim_box(&mut self, a: [f32; 2], b: [f32; 2], pick: Pick) {
        if self.selection.pending.is_some() {
            return;
        }
        let edit = &self.core.document.edit;
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        prune(
            &mut p.parts,
            &p.request.generator.provenance,
            edit,
            &self.selection.deferred,
        );
        let mut input = Collector::default();
        if input.drag(a, b) {
            self.run_part(pick, input);
        }
    }
    /// Switches the last picked Object part directly to candidate `index`
    /// (`0..candidates`, ordered tightest to broadest) from the same prompt,
    /// reusing the cached image embedding and keeping the popup's anchor steady.
    pub(in crate::app) fn select_candidate(&mut self, index: u8) {
        if self.selection.pending.is_some() {
            return;
        }
        let edit = &self.core.document.edit;
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        prune(
            &mut p.parts,
            &p.request.generator.provenance,
            edit,
            &self.selection.deferred,
        );
        let (Some(mask), Some(made), Some(last)) =
            (p.parts.mask, p.parts.made, p.last_pick.clone())
        else {
            return;
        };
        if component_raster(edit, mask, made.component) != Some(last.raster.as_str()) {
            p.last_pick = None;
            return;
        }
        let next = index.min(last.candidates.saturating_sub(1));
        if last.candidate == Some(next) {
            return;
        }
        let target = Target::Regenerate {
            mask,
            component: made.component,
        };
        let request = Request {
            generator: p.request.generator.clone(),
            target,
        };
        if !Guard::of(edit, target).still_names(edit, target) {
            self.selection.end_prompting();
            self.selection.failure = None;
            self.core.messages.warn(masks_changed(&request.generator));
            return;
        }
        let cached = last
            .cached_input
            .filter(|(c, _)| *c == content(edit.recipe()))
            .map(|(_, input)| input);
        self.selection.failure = None;
        self.start_selection_with_cache(
            request,
            Some(last.input),
            true,
            Some(last.join),
            last.viewport,
            Some(next),
            Some(last.edge),
            Some(last.bounds),
            last.edge_open,
            cached,
        );
    }
    /// Re-refines the last picked Object part with `edge`, reusing the cached
    /// image embedding and keeping the popup's anchor and popover state steady.
    pub(in crate::app) fn refine_last_pick(&mut self, edge: MaskEdge) {
        if self.selection.pending.is_some() {
            return;
        }
        let edit = &self.core.document.edit;
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        prune(
            &mut p.parts,
            &p.request.generator.provenance,
            edit,
            &self.selection.deferred,
        );
        let (Some(mask), Some(made), Some(last)) =
            (p.parts.mask, p.parts.made, p.last_pick.clone())
        else {
            return;
        };
        if component_raster(edit, mask, made.component) != Some(last.raster.as_str()) {
            p.last_pick = None;
            return;
        }
        if let Some(pick) = p.last_pick.as_mut() {
            pick.asked_edge = edge;
        }
        if edge == last.applied_edge {
            return;
        }
        if let Some(pick) = p.last_pick.as_mut() {
            pick.edge = edge;
        }
        let target = Target::Regenerate {
            mask,
            component: made.component,
        };
        let request = Request {
            generator: p.request.generator.clone(),
            target,
        };
        if !Guard::of(edit, target).still_names(edit, target) {
            self.selection.end_prompting();
            self.selection.failure = None;
            self.core.messages.warn(masks_changed(&request.generator));
            return;
        }
        let cached = last
            .cached_input
            .filter(|(c, _)| *c == content(edit.recipe()))
            .map(|(_, input)| input);
        self.selection.failure = None;
        self.start_selection_with_cache(
            request,
            Some(last.input),
            true,
            Some(last.join),
            last.viewport,
            last.candidate,
            Some(edge),
            Some(last.bounds),
            last.edge_open,
            cached,
        );
    }
    /// Active `(candidate, candidates, bounds)` for the last picked Object
    /// part, when the component still holds that part's raster and more than
    /// one scope exists.
    #[cfg(test)]
    pub(in crate::app) fn active_candidates(&self) -> Option<(u8, u8, [f32; 4])> {
        let p = self.selection.prompting.as_ref()?;
        let (mask, made, last) = (p.parts.mask?, p.parts.made?, p.last_pick.as_ref()?);
        if last.candidates <= 1
            || component_raster(&self.core.document.edit, mask, made.component)
                != Some(last.raster.as_str())
        {
            return None;
        }
        Some((last.candidate?, last.candidates, last.bounds))
    }
    /// Active floating popup state for the last picked Object part, when the
    /// component still holds that part's raster.
    pub(in crate::app) fn active_pick_mut(&mut self) -> Option<&mut LastPick> {
        let edit = &self.core.document.edit;
        let p = self.selection.prompting.as_mut()?;
        let (mask, made) = (p.parts.mask?, p.parts.made?);
        let last = p.last_pick.as_mut()?;
        if component_raster(edit, mask, made.component) != Some(last.raster.as_str()) {
            return None;
        }
        Some(last)
    }
    /// Closes the floating Refine Edge popover if it is open on the active pick.
    pub(in crate::app) fn close_active_edge_popover(&mut self) -> bool {
        if let Some(last) = self.active_pick_mut()
            && last.edge_open
        {
            last.edge_open = false;
            return true;
        }
        false
    }
    /// Runs the model on `input` for the part `pick` names. The first part
    /// makes what the request asks for, a new mask or a component of the
    /// mask it names; each after it regenerates that component, as the
    /// union of the parts.
    fn run_part(&mut self, pick: Pick, input: Collector) {
        let edit = &self.core.document.edit;
        let Some(Prompting {
            request,
            parts,
            viewport,
            ..
        }) = &self.selection.prompting
        else {
            return;
        };
        let generator = request.generator.clone();
        let viewport = *viewport;
        if pick == Pick::Remove && parts.made.is_none() {
            self.core
                .messages
                .note("Nothing selected yet. Click an object to select it first.");
            return;
        }
        let (target, join) = match (parts.mask, parts.made) {
            (Some(mask), Some(made)) => {
                let target = Target::Regenerate {
                    mask,
                    component: made.component,
                };
                let join = match pick {
                    Pick::Another | Pick::Remove => Join {
                        others: parts.parts.clone(),
                        at: parts.parts.len(),
                        remove: pick == Pick::Remove,
                    },
                    Pick::Replace => Join::alone(),
                };
                (target, join)
            }
            _ => (request.target, Join::alone()),
        };
        let request = Request { generator, target };
        // The mask a part joins, and the component it regenerates, must
        // still be there ([`prune`] let go of a component that isn't).
        if !Guard::of(edit, target).still_names(edit, target) {
            self.selection.end_prompting();
            self.selection.failure = None;
            self.core.messages.warn(masks_changed(&request.generator));
            return;
        }
        self.selection.failure = None;
        self.start_selection(
            request,
            Some(input.input()),
            true,
            Some(join),
            viewport,
            None,
            None,
            None,
            false,
        );
    }
    /// Starts `request`, automatic or with the clicks and box of `input`, as
    /// the open aiming's own when `aimed` ([`Pending::aimed`]): the worker
    /// thread renders its input, which is then handed back to be sent.
    /// A part's result is joined to the parts `join` names
    /// ([`Pending::join`]).
    /// Every start is checked against the limits, as the masks can change
    /// while aiming; the result then applies only to the masks as they were
    /// here ([`Guard`]).
    #[allow(clippy::too_many_arguments)]
    fn start_selection(
        &mut self,
        request: Request,
        input: Option<ViewerInput>,
        aimed: bool,
        join: Option<Join>,
        viewport: Option<[f32; 4]>,
        candidate: Option<u8>,
        edge: Option<MaskEdge>,
        anchor_bounds: Option<[f32; 4]>,
        edge_open: bool,
    ) {
        self.start_selection_with_cache(
            request,
            input,
            aimed,
            join,
            viewport,
            candidate,
            edge,
            anchor_bounds,
            edge_open,
            None,
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn start_selection_with_cache(
        &mut self,
        request: Request,
        input: Option<ViewerInput>,
        aimed: bool,
        join: Option<Join>,
        viewport: Option<[f32; 4]>,
        candidate: Option<u8>,
        edge: Option<MaskEdge>,
        anchor_bounds: Option<[f32; 4]>,
        edge_open: bool,
        cached_input: Option<mask_generator::CachedInput>,
    ) {
        // Every selection started in the window comes through here, one that runs by itself
        // or is tried again included: a mask's White Balance selector gives way to it.
        self.view.masking.drop_light_pick(&self.context);
        self.start_selection_full(
            request,
            input,
            aimed,
            join,
            viewport,
            candidate,
            edge,
            anchor_bounds,
            edge_open,
            cached_input,
            None,
            None,
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn start_selection_full(
        &mut self,
        request: Request,
        input: Option<ViewerInput>,
        aimed: bool,
        join: Option<Join>,
        viewport: Option<[f32; 4]>,
        candidate: Option<u8>,
        edge: Option<MaskEdge>,
        anchor_bounds: Option<[f32; 4]>,
        edge_open: bool,
        cached_input: Option<mask_generator::CachedInput>,
        job_id: Option<u64>,
        custom_name: Option<String>,
    ) {
        if let Err(why) = self.room_for(&request) {
            self.core.messages.warn(why);
            return;
        }
        let Some(image) = self.core.document.full().cloned() else {
            return;
        };
        let load = self.core.document.load_id();
        let offer = request.generator.clone();
        let (Some(ledger), Some(lifecycle)) = (
            self.core.extensions.mask_ledger(&offer.extension),
            self.core.extensions.mask_lifecycle(&offer.extension),
        ) else {
            self.core
                .messages
                .warn(format!("{} isn't installed", offer.extension));
            return;
        };
        self.core.wake_now();
        let text: String = match &input {
            None => format!("Finding the {}…", request.generator.name().to_lowercase()),
            Some(_) => "Selecting…".into(),
        };
        self.core.messages.note(text);
        let (generation, cancel) = self.selection.task.start();
        let recipe = self.core.document.edit.recipe().clone();
        self.selection.pending = Some(Pending {
            guard: Guard::of(&self.core.document.edit, request.target),
            aimed,
            input: input.clone(),
            join,
            viewport,
            candidate,
            edge,
            edge_open,
            anchor_bounds,
            cached_input: cached_input.clone(),
            job_id,
            custom_name,
            request,
            call: Call {
                load,
                generation,
                cancel: cancel.clone(),
                lifecycle,
                phase: Phase::Preparing,
            },
        });
        let tx = self.core.tx.clone();
        let job = mask_generator::Prepare {
            load,
            generation,
            cancel,
            image,
            recipe,
            ledger,
            generator: offer.generator,
            input,
            viewport,
            candidate,
            edge,
            cached_input,
        };
        self.selection.worker.call(
            move || mask_generator::prepare(job),
            move || mask_generator::done(load, generation, Err(stopped())),
            tx,
            self.core.wake.clone(),
        );
    }
    /// A request has its input rendered: it is sent, unless it was given up
    /// on meanwhile, when its buffers are let go of.
    pub(in crate::app) fn mask_prepared(&mut self, prepared: mask_generator::Prepared) {
        let (load, generation) = (prepared.load, prepared.generation);
        if load != self.core.document.load_id() || generation != self.selection.task.id() {
            return self.settle_deferred();
        }
        let Some(Pending {
            request,
            call: Call {
                phase: Phase::Preparing,
                ..
            },
            ..
        }) = &self.selection.pending
        else {
            return self.settle_deferred();
        };
        let offer = request.generator.clone();
        if self.void_if_moved() {
            return;
        }
        let ready = match prepared.result {
            Ok(ready) => ready,
            Err(failure) => {
                return self.selection_done(Done {
                    load,
                    generation,
                    result: Err(failure),
                });
            }
        };
        let asked = ready.params.clone();
        let crop = ready.crop;
        let cached_input = ready.cached_input;
        match self
            .core
            .extensions
            .generate_mask(&offer, ready.params, ready.buffers)
        {
            Ok(ticket) => {
                if let Some(pending) = self.selection.pending.as_mut() {
                    pending.cached_input = Some(cached_input);
                    pending.call.phase = Phase::Sent {
                        ticket,
                        asked: Box::new(asked),
                        crop,
                    };
                }
            }
            Err(why) => self.selection_done(Done {
                load,
                generation,
                result: Err(Failure::Failed(why)),
            }),
        }
    }
    /// The one outcome of request `ticket`: its answer is kept
    /// as a raster on the worker thread, its failure ends the selection. An
    /// outcome nothing waits for any more (cancelled, superseded, another
    /// photo) is dropped, and its buffers with it.
    pub(in crate::app) fn mask_answered(
        &mut self,
        extension: &str,
        ticket: u64,
        result: Result<Value, RemoteError>,
        buffers: Option<Returned>,
    ) {
        let Some(Pending { request, call, .. }) = &mut self.selection.pending else {
            return;
        };
        let offer = &request.generator;
        if offer.extension != extension
            || !matches!(call.phase, Phase::Sent { ticket: t, .. } if t == ticket)
        {
            return self.settle_deferred();
        }
        let Phase::Sent { asked, crop, .. } = std::mem::replace(&mut call.phase, Phase::Finishing)
        else {
            return;
        };
        let (load, generation, cancel) = (call.load, call.generation, call.cancel.clone());
        let provenance = offer.provenance.clone();
        let answer = result.map_err(mask_generator::failure).and_then(|value| {
            let answer: MaskGenerated = serde_json::from_value(value)
                .map_err(|e| Failure::Failed(format!("the extension's answer: {e}")))?;
            answer
                .validate()
                .map_err(|e| Failure::Failed(format!("the extension's answer: {}", e.message)))?;
            Ok(answer)
        });
        let (answer, buffers) = match (answer, buffers) {
            (Ok(answer), Some(buffers)) => (answer, buffers),
            (result, _) => {
                let failure = result.err().unwrap_or_else(|| {
                    Failure::Failed("the extension answered without its coverage".into())
                });
                return self.selection_done(Done {
                    load,
                    generation,
                    result: Err(failure),
                });
            }
        };
        let job = mask_generator::Finish {
            load,
            generation,
            cancel,
            asked: *asked,
            answer,
            buffers,
            provenance,
            crop,
        };
        let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
        self.selection.worker.call(
            move || mask_generator::finish(job),
            move || mask_generator::done(load, generation, Err(stopped())),
            tx,
            wake,
        );
    }
    /// After the host's outcomes: a request whose extension moved on in its
    /// lifecycle is void in any phase, and one whose outcome
    /// can't come any more (its request is gone from the host) ends now.
    /// Aiming at a generator that can't run any more (disabled, Failed, gone)
    /// ends, and rasters set aside for a selection that ended without a
    /// result are let go of.
    pub(in crate::app) fn check_mask_requests(&mut self) {
        if self.void_if_moved() {
            return;
        }
        if let Some(Pending {
            request,
            call:
                Call {
                    phase: Phase::Sent { ticket, .. },
                    load,
                    generation,
                    ..
                },
            ..
        }) = &self.selection.pending
            && !self
                .core
                .extensions
                .mask_in_flight(&request.generator.extension, *ticket)
        {
            let offer = &request.generator;
            let done = Done {
                load: *load,
                generation: *generation,
                result: Err(Failure::Failed(format!(
                    "{} stopped before it answered",
                    offer.extension
                ))),
            };
            self.selection_done(done);
        }
        if let Some(Prompting { request, .. }) = &self.selection.prompting
            && let Err(why) = self.core.extensions.mask_ready(&request.generator)
        {
            self.selection.end_prompting();
            self.core.messages.note(why);
        }
        self.settle_deferred();
    }
    /// Ends the running request at once if its extension has
    /// moved on in its lifecycle since it started: busy clears, the worker's
    /// job is cancelled, a request sent is withdrawn (its buffers stay leased
    /// until the program answers) and nothing is recorded. Returns whether it
    /// did.
    fn void_if_moved(&mut self) -> bool {
        let Some(Pending { request, call, .. }) = &self.selection.pending else {
            return false;
        };
        let offer = &request.generator;
        let now = self.core.extensions.mask_lifecycle(&offer.extension);
        if now == Some(call.lifecycle) {
            return false;
        }
        let name = offer.extension.clone();
        let reason = format!("Selection stopped: {name} was stopped");
        self.selection.cancel_with("extension_unavailable", &reason);
        self.core.messages.note(reason);
        self.core.wake_now();
        self.settle_deferred();
        true
    }
    /// Lets go of the rasters set aside while a selection ran, once none runs:
    /// each is discarded unless the edit, its History or Before names it.
    fn settle_deferred(&mut self) {
        if self.selection.pending.is_none() {
            for id in std::mem::take(&mut self.selection.deferred) {
                self.discard_raster(&id);
            }
        }
    }
    /// The setup card's Download: asks the generator's extension to set it up.
    pub(in crate::app) fn setup_generator(&mut self, offer: &Offer) {
        self.core.wake_now();
        if let Err(why) = self
            .core
            .extensions
            .setup_mask(&offer.extension, &offer.generator)
        {
            self.core.messages.fail(why);
        }
    }
    /// A generator's setup finished: the request that asked for it goes on,
    /// automatic or aimed as it was.
    pub(in crate::app) fn mask_setup_done(
        &mut self,
        extension: &str,
        generator: &str,
        result: Result<Value, RemoteError>,
    ) {
        let waiting = match &self.selection.prompt {
            Some(Prompt::Setup {
                request,
                setup,
                guard,
                then,
            }) if request.generator.extension == extension
                && request.generator.generator == generator =>
            {
                Some((request.clone(), setup.what.clone(), guard.clone(), *then))
            }
            _ => None,
        };
        match result {
            Ok(_) => {
                let what = waiting
                    .as_ref()
                    .map_or_else(|| "The model".to_owned(), |(_, what, ..)| what.clone());
                self.core.messages.done(format!("{what} installed"));
                if let Some((request, _, guard, then)) = waiting {
                    self.selection.prompt = None;
                    if !guard.still_names(&self.core.document.edit, request.target) {
                        self.core.messages.warn(format!(
                            "The masks changed while setting up. Start {} again from the mask you want.",
                            request.generator.name()
                        ));
                    } else {
                        // Checked here too, not only by each pass's
                        // cleanup: a setup finishing in the pass the user
                        // left Masking in is handled before the cleanup.
                        let on_mask = !self.masking_left_since_aiming();
                        // A selection started meanwhile (a component's
                        // Regenerate, or an Object's part, which the setup
                        // card leaves shown)
                        // holds the worker, and a request made now would be
                        // dropped as a second click: say to ask again instead.
                        // Aiming waits for no worker, so it begins as asked.
                        if then == Resume::Select
                            && request.generator.takes_none()
                            && self.selection.pending.is_some()
                        {
                            self.core.messages.warn(format!(
                                "{what} installed; choose Select {} again once the running \
                                 selection finishes",
                                request.generator.name()
                            ));
                            return;
                        }
                        match then {
                            Resume::Nothing => {}
                            Resume::Aim if !on_mask => {}
                            Resume::Aim => self.begin_aiming(request),
                            Resume::Select if !request.generator.takes_none() => {
                                self.begin_aiming(request);
                            }
                            Resume::Select => self.request_selection(request),
                        }
                    }
                }
            }
            Err(e) if e.code == rawmakase_extensions::protocol::ErrorCode::Cancelled => {
                self.core.messages.note("Download cancelled");
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Not set up: {}", e.message)),
        }
    }
    pub(in crate::app) fn cancel_selection(&mut self) {
        self.core.wake_now();
        self.selection.cancel();
        self.settle_deferred();
        self.core.messages.note("Selection cancelled");
    }
    /// A selection finished: apply it if it is still the one wanted and the edit it
    /// was made for still stands, else drop it.
    pub(in crate::app) fn selection_done(&mut self, done: Done) {
        self.apply_done(done);
        // Results set aside while this one ran: let go of the ones nothing took.
        self.settle_deferred();
        self.core.wake_now();
    }
    fn apply_done(&mut self, done: Done) {
        let result = done.result;
        if done.load != self.core.document.load_id() || done.generation != self.selection.task.id()
        {
            self.discard_generated(result.ok());
            return;
        }
        self.selection.task.finish(done.generation);
        let Some(pending) = self.selection.pending.take() else {
            self.discard_generated(result.ok());
            return;
        };
        let request = pending.request;
        let adds_part = matches!(request.target, Target::Component { .. });
        let aimed = pending.aimed;
        let job_id = pending.job_id;
        let custom_name = pending.custom_name;
        let generated = match result {
            Ok(generated) => generated,
            Err(Failure::Cancelled) => {
                if self
                    .core
                    .extensions
                    .mask_lifecycle(&request.generator.extension)
                    != Some(pending.call.lifecycle)
                {
                    self.selection.fail_job(
                        job_id,
                        "extension_unavailable",
                        format!(
                            "Selection stopped: {} was stopped",
                            request.generator.extension
                        ),
                    );
                } else {
                    self.selection
                        .fail_job(job_id, "cancelled", "Selection was cancelled");
                }
                return;
            }
            Err(Failure::NeedsSetup(setup)) => {
                if job_id.is_some() {
                    self.selection.fail_job(
                        job_id,
                        "needs_setup",
                        format!("Install {} in RAWmakase before using this mask", setup.what),
                    );
                    return;
                }
                let then = if pending.input.is_some() {
                    Resume::Aim
                } else {
                    Resume::Select
                };
                self.selection.end_prompting();
                self.selection.prompt = Some(Prompt::Setup {
                    request,
                    setup,
                    guard: pending.guard,
                    then,
                });
                return;
            }
            Err(failure) => {
                let message = failure.message();
                if job_id.is_some() {
                    self.selection
                        .fail_job(job_id, "selection_failed", &message);
                    self.core.messages.fail(message);
                    return;
                }
                self.core.messages.fail(message);
                self.selection.failure = Some(Failed {
                    request,
                    failure,
                    guard: pending.guard,
                    input: pending.input,
                    aimed,
                    join: pending.join,
                    viewport: pending.viewport,
                    candidate: pending.candidate,
                    edge: pending.edge,
                });
                return;
            }
        };
        // An extension disabled, uninstalled or loaded again since: its
        // answer is void, even one that came before.
        if self
            .core
            .extensions
            .mask_lifecycle(&request.generator.extension)
            != Some(pending.call.lifecycle)
        {
            self.selection.fail_job(
                job_id,
                "extension_unavailable",
                format!(
                    "Selection stopped: {} was stopped",
                    request.generator.extension
                ),
            );
            self.discard_generated(Some(generated));
            return;
        }
        if !pending
            .guard
            .holds(&self.core.document.edit, request.target)
        {
            let why = "The masks changed while selecting; nothing was added";
            self.selection.fail_job(job_id, "stale_target", why);
            self.core.messages.warn(why);
            self.discard_generated(Some(generated));
            return;
        }
        // A part's raster joins the parts beside it: the component takes
        // their union.
        let part_id = generated.id.clone();
        let part = generated.id.clone();
        let (candidate, candidates) = (generated.candidate, generated.candidates);
        let joined = match &pending.join {
            Some(join) => {
                let mut parts = join.others.clone();
                parts.insert(
                    join.at.min(parts.len()),
                    Part {
                        raster: generated.id.clone(),
                        given: generated.source.input.clone(),
                        remove: join.remove,
                    },
                );
                Some(parts)
            }
            None => None,
        };
        let generated = match joined.as_deref() {
            Some(parts) if parts.len() > 1 => match union(parts, &generated.source) {
                Ok((union, empty)) => {
                    // When a fresh Deselect's scope removes the entire mask
                    // (e.g. Alt-clicking a sleeve selects the whole shirt),
                    // step down to the next tighter candidate automatically.
                    // Explicitly picking a broader scope in the popup is still
                    // allowed to leave the mask empty so the user can explore.
                    if empty
                        && pending.anchor_bounds.is_none()
                        && let Some(next) = candidate.and_then(|c| c.checked_sub(1))
                        && pending.candidate.is_none_or(|asked| next < asked)
                        && let Some(ref join) = pending.join
                        && join.remove
                        && let Some(input) = pending.input
                    {
                        let join = join.clone();
                        // Release rejected rasters before starting the next
                        // retry so the pending-request guard does not retain
                        // them for the whole Deselect chain.
                        if !join.others.iter().any(|p| p.raster == union.id) {
                            self.discard_generated(Some(union));
                        }
                        if !join.others.iter().any(|p| p.raster == generated.id) {
                            self.discard_generated(Some(generated));
                        }
                        self.start_selection_with_cache(
                            request,
                            Some(input),
                            aimed,
                            Some(join),
                            pending.viewport,
                            Some(next),
                            pending.edge,
                            None,
                            false,
                            pending.cached_input,
                        );
                        return;
                    }
                    union
                }
                Err(why) => {
                    self.selection.fail_job(job_id, "selection_failed", &why);
                    self.discard_generated(Some(generated));
                    self.core.messages.warn(why);
                    return;
                }
            },
            _ => generated,
        };
        // The raster of a part alone, once its union is kept: aiming holds
        // it while it is open, and lets go of it after.
        let part = (part != generated.id).then_some(part);
        if let Some(part) = &part
            && !(aimed && self.selection.prompting.is_some())
        {
            self.selection.deferred.push(part.clone());
        }
        // The rasters this would add, with every other the edit and its History
        // refer to, and the parts' own rasters, which stay in memory unsaved
        // while the picking goes on.
        let edit = &self.core.document.edit;
        let history = edit.history().saved(edit.recipe());
        let held = history.mask_asset_ids();
        let picking = self
            .selection
            .prompting
            .as_ref()
            .map(|p| p.parts.own_rasters())
            .unwrap_or_default();
        let ids: Vec<&str> = edit
            .recipe()
            .mask_asset_ids()
            .chain(held.iter().copied())
            .chain(picking.iter().map(String::as_str))
            .chain(joined.iter().flatten().map(|p| p.raster.as_str()))
            .chain([generated.id.as_str()])
            .collect();
        let bytes = crate::storage::mask_assets::decoded_bytes(ids);
        if bytes > crate::storage::mask_assets::EDIT_BYTES {
            let why = "This photo's masks use too much memory for another selection";
            self.selection.fail_job(job_id, "limit_reached", why);
            self.core.messages.warn(why);
            self.discard_generated(Some(generated));
            if let Some(part) = &part {
                self.discard_raster(part);
            }
            return;
        }
        let raster = generated.id.clone();
        let shape = MaskShape::Bitmap(BitmapMask {
            id: generated.id,
            width: generated.width,
            height: generated.height,
            sampling: BITMAP_SAMPLING,
            source: Some(generated.source),
        });
        // The mask and its History step are named as a mask holds the name.
        let name = crate::model::masks::fit_name(request.generator.name()).to_owned();
        let invert = request.generator.invert;
        // Each part picked is a selection, whatever it does to the
        // component; Regenerate finds one again.
        let step = match request.target {
            Target::Regenerate { .. } if pending.join.is_none() => format!("Regenerate {name}"),
            _ => format!("Select {name}"),
        };
        // `start_selection` asked for room, and the guard held its mask, so
        // the masks take it; the model refuses past the limits all the same.
        // `Err(None)`: the mask it was for is gone.
        let at = request
            .target
            .mask()
            .map(|id| self.core.document.edit.mask_index(id));
        let added =
            self.change_edit(
                Some(crate::app::history::Step::new(step, "")),
                |r| match request.target {
                    Target::NewMask => {
                        let mut component = MaskComponent::new(shape);
                        component.invert = invert;
                        // Numbered as a new brush or gradient is ("Sky 2"), so
                        // a second selection doesn't share the first's name.
                        let group_name = match &custom_name {
                            Some(custom) => {
                                let fitted = crate::model::masks::fit_name(custom.trim())
                                    .trim_end()
                                    .to_owned();
                                let existing = crate::model::masks::display_names(&r.masks);
                                if existing.iter().any(|n| n == &fitted) {
                                    // Leave room for the numeric suffix (" 99", 3 bytes) before
                                    // numbering so the result stays within MAX_NAME_BYTES without
                                    // truncating the suffix back off.
                                    let room = crate::model::masks::MAX_NAME_BYTES - " 99".len();
                                    let base =
                                        fitted[..fitted.floor_char_boundary(room)].trim_end();
                                    crate::model::masks::new_name(&r.masks, base)
                                } else {
                                    fitted
                                }
                            }
                            None => crate::model::masks::fit_name(&crate::model::masks::new_name(
                                &r.masks, &name,
                            ))
                            .to_owned(),
                        };
                        let group = MaskGroup {
                            name: group_name,
                            components: vec![component],
                            ..Default::default()
                        };
                        crate::model::masks::add_mask(&mut r.masks, group)
                            .map(|m| (m, 0))
                            .map_err(|full| Some(full.message()))
                    }
                    Target::Component { op, .. } => {
                        let mask = at.flatten().ok_or(None)?;
                        let group = &mut r.masks[mask];
                        let mut component = MaskComponent::new(shape);
                        component.op = op;
                        component.invert = invert;
                        group
                            .add_component(component)
                            .map(|c| (mask, c))
                            .map_err(|full| Some(full.message()))
                    }
                    Target::Regenerate { component, .. } => {
                        let mask = at.flatten().ok_or(None)?;
                        let c = r.masks[mask].components.get_mut(component).ok_or(None)?;
                        c.shape = shape;
                        Ok((mask, component))
                    }
                },
            );
        let selected = match added {
            Ok(at) => {
                if job_id.is_some() {
                    self.sync_command_revision();
                    self.selection.complete_job(
                        job_id,
                        at.0,
                        at.1,
                        self.core.document.load_id(),
                        self.core.automation.revision,
                    );
                }
                Some(at)
            }
            Err(why) => {
                let message = why
                    .clone()
                    .unwrap_or_else(|| "The masks changed while selecting".into());
                self.selection.fail_job(job_id, "not_applied", message);
                if let Some(why) = why {
                    self.core.messages.warn(why);
                }
                None
            }
        };
        if selected.is_none() {
            // Not added: nothing refers to the raster, nor to the part's.
            self.discard_raster(&raster);
            if let Some(part) = &part {
                self.discard_raster(part);
            }
        }
        if let Some((mask, component)) = selected
            && let Some(id) = self.core.document.edit.mask_id(mask)
        {
            if aimed
                && let Some(p) = &mut self.selection.prompting
                && let Some(joined) = joined
            {
                let edit = &self.core.document.edit;
                let parts = &mut p.parts;
                if let Some(c) = component_of(edit, id, component) {
                    parts.made = Some(Made {
                        component,
                        op: c.op,
                        invert: c.invert,
                    });
                }
                parts.mask = Some(id);
                parts.seen.push((raster.clone(), joined.clone()));
                parts.parts = joined;
                p.last_pick = match (pending.input, pending.join) {
                    (Some(input), Some(join)) => {
                        let bounds = pending
                            .anchor_bounds
                            .unwrap_or_else(|| coverage_bounds(&part_id, &input));
                        let applied_edge = pending.edge.unwrap_or_default();
                        // Preserve any edge/popover changes the user made while
                        // a refinement on this same pick was still in flight so
                        // the next frame immediately applies them instead of
                        // reverting the slider.
                        let in_flight_pick = p
                            .last_pick
                            .as_ref()
                            .filter(|_| pending.anchor_bounds.is_some());
                        let edge = in_flight_pick.map_or(applied_edge, |old| old.edge);
                        let edge_open =
                            in_flight_pick.map_or(pending.edge_open, |old| old.edge_open);
                        Some(LastPick {
                            raster: raster.clone(),
                            input,
                            viewport: pending.viewport,
                            join,
                            candidate,
                            candidates: candidates.unwrap_or(1),
                            edge,
                            applied_edge,
                            // Changes made while this refinement ran are
                            // still to be asked for.
                            asked_edge: applied_edge,
                            edge_open,
                            bounds,
                            cached_input: pending.cached_input.map(|c| (pending.guard.content, c)),
                        })
                    }
                    _ => None,
                };
                // The picking goes on with the component it made selected.
                p.at = Some((id, component));
            }
            self.view.masking.end_drag();
            self.view
                .masking
                .select_after_selection(id, component, &self.context);
            // However the selection, History or the sliders moved while the part
            // was found, it is new now; only O pressed meanwhile outweighs it.
            if adds_part && self.view.masking.overlay_choice.is_none() {
                self.composed_selected_mask();
            }
            // The render the edit started was scheduled before the new mask was
            // selected, so it draws no overlay; with neutral sliders nothing else would
            // show the mask until some later change. Render again, now with it.
            self.schedule();
            self.core.messages.note(format!("{name} selected"));
        }
    }
    /// Forgets the raster of a result the edit did not take, so results the user never
    /// sees (superseded, stale, over budget) do not stay in memory.
    fn discard_generated(&mut self, generated: Option<Generated>) {
        if let Some(generated) = generated {
            self.discard_raster(&generated.id);
        }
    }
    /// Forgets an unsaved raster unless the edit, its History or Before still names it
    /// (the same coverage selected twice has one ID).
    fn discard_raster(&mut self, id: &str) {
        // A selection still running may produce the same coverage, and so the same ID:
        // decided once it has finished.
        //
        // A part that failed joins the parts it was asked beside when it is
        // tried again, so their rasters wait for as long as Try again is
        // offered.
        let retry_joins = (self.selection.failure.as_ref())
            .and_then(|f| f.join.as_ref())
            .is_some_and(|j| j.others.iter().any(|p| p.raster == id));
        if self.selection.pending.is_some() || retry_joins {
            self.selection.deferred.push(id.to_string());
            return;
        }
        let prompting_holds = self.selection.prompting.as_ref().is_some_and(|p| {
            p.parts.parts.iter().any(|part| part.raster == id)
                || p.parts
                    .seen
                    .iter()
                    .any(|(u, parts)| u == id || parts.iter().any(|part| part.raster == id))
                || p.last_pick.as_ref().is_some_and(|last| {
                    last.raster == id || last.join.others.iter().any(|part| part.raster == id)
                })
        });
        let edit = &self.core.document.edit;
        let named = prompting_holds
            || edit.recipe().mask_asset_ids().any(|i| i == id)
            || edit
                .history()
                .saved(edit.recipe())
                .mask_asset_ids()
                .contains(id)
            || self
                .core
                .document
                .before
                .as_ref()
                .is_some_and(|r| r.mask_asset_ids().any(|i| i == id));
        if !named {
            crate::storage::mask_assets::discard_unsaved(id);
        }
    }
    /// AI Denoise's installer finished: the photo shown asks for its result.
    pub(in crate::app) fn model_installed(
        &mut self,
        result: Result<(), crate::model_install::InstallError>,
    ) {
        match result {
            Ok(()) => {
                self.core.messages.done("AI Denoise model installed");
                self.core.document.ai = Default::default();
                self.schedule();
            }
            Err(why) => self
                .core
                .messages
                .fail(format!("Model not installed: {why}")),
        }
    }
    /// Asks the installer to download AI Denoise's model.
    pub(in crate::app) fn install_model(&mut self) {
        self.core.wake_now();
        let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
        self.core.ai_denoise_model.install(None, tx, wake);
    }
}

/// What a request whose worker job panicked, or whose worker is gone, ends in.
fn stopped() -> Failure {
    Failure::Failed("the selection stopped unexpectedly".into())
}

#[cfg(test)]
mod extension_tests;
#[cfg(test)]
mod shots;
#[cfg(test)]
mod tests;
