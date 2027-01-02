//! Headless Develop document state, edit session ownership, and plain render
//! metadata types independent of `egui`.
use crate::app::develop::ai_denoise_state::Photo as AiDenoisePhoto;
use crate::app::develop::ai_upscale_state::Photo as AiUpscalePhoto;
use crate::app::shell::undo_log::sequence;
use crate::app::task::Task;
use crate::app::worker::OpenedFrom;
use crate::catalog::{PhotoId, Snapshot};
use crate::model::recipe::Recipe;
use crate::{
    camera_data::{CameraImage, Metadata},
    export_settings::ExportOptions,
};
use std::{path::PathBuf, sync::Arc};

/// Label shown over the camera thumbnail view when no camera look name is present.
pub const CAMERA_THUMBNAIL_LABEL: &str = "Camera thumbnail: embedded JPEG, no edits";

/// A camera's embedded JPEG thumbnail decoded to sRGB on a worker thread, without
/// any GUI texture handle. Frontends upload and color-manage it for display.
#[derive(Clone)]
pub struct CameraThumbnail {
    pub srgb: image::RgbImage,
    pub look: Option<String>,
}

impl CameraThumbnail {
    /// The view's label over the photo.
    pub fn label(&self) -> String {
        match &self.look {
            Some(look) => format!("Camera thumbnail: {look}, embedded JPEG, no edits"),
            None => CAMERA_THUMBNAIL_LABEL.to_owned(),
        }
    }
}

/// Whether a snapshot rename field still needs to take keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotRenameFocus {
    Pending,
    Taken,
}

/// A snapshot's name as it is being typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotRenaming {
    pub id: i64,
    pub name: String,
    /// The field takes the keyboard once, when renaming starts.
    pub focus: SnapshotRenameFocus,
}

/// The open photo's snapshots, and the one being named.
#[derive(Default)]
pub struct Snapshots {
    pub list: Vec<Snapshot>,
    pub renaming: Option<SnapshotRenaming>,
}

#[derive(Default)]
pub struct Document {
    /// The photo's load: started when it opens, ended when it closes, and invalidated
    /// alone when the photo stays but what its load would bring no longer counts
    /// (quitting, or the file moving while it loads). Only [`Document::open`],
    /// [`Document::close`] and [`Document::invalidate_load`] change it with the document.
    load: Task,
    /// When the current document's open started, so the loading badge over a
    /// current Standard stand-in can wait briefly before appearing.
    load_started: Option<std::time::Instant>,
    /// The settings, their History and whether they still need saving.
    pub edit: crate::edit_session::EditSession,
    pub path: Option<PathBuf>,
    pub metadata: Option<Metadata>,
    image: Option<Arc<CameraImage>>,
    /// How the decoded photo's colors spread, for Auto black & white, and the
    /// negative conversion they were measured through; measured on first use, and
    /// again for another conversion.
    color_spread: ColorSpreadCell,
    /// A conversion to black & white waiting for the photo to decode, for its
    /// Auto mix.
    pub pending_treatment: Option<PendingTreatment>,
    /// The photo's own export options, as read with its edit: nothing changes
    /// them while it is open, and a save writes them back with the edit.
    pub export: ExportOptions,
    pub catalog_photo: Option<PhotoId>,
    /// Why opening the photo failed: no image is coming.
    pub failed: Option<String>,
    pub lightroom_notice: String,
    /// Lightroom's history for the open catalog photo, oldest first.
    pub lightroom_history: Vec<crate::catalog::HistoryStep>,
    /// What Before shows when not the photo's starting settings: a History step,
    /// snapshot or the edit copied to it. Not saved, as in Lightroom.
    pub before: Option<Recipe>,
    /// The open catalog photo's Snapshots.
    pub snapshots: Snapshots,
    /// The photo's Lightroom settings, as read with its edit, to apply once its
    /// profiles arrive.
    pub pending_lightroom: Option<String>,
    /// Captured with the starting edit. Lightroom stores this on the photo, not in its settings.
    pub lightroom_orientation: Option<crate::model::orientation::Orientation>,
    /// The photo's file as it was when it was opened: what an export of the edit
    /// shown checks it still has. For a photo opened from its editable preview,
    /// the original's identity the catalog recorded for the copy.
    pub file: Option<crate::storage::Identity>,
    /// What the photo was opened from, once its header arrived: its original, or
    /// its editable preview, until the photo opens again. Only the loader's
    /// header sets it.
    pub from: OpenedFrom,
    /// Where the edit on screen started from.
    pub origin: EditOrigin,
    /// The raw defaults for this photo, once its profiles are known: what Reset
    /// returns to and Before shows.
    pub defaults: Option<crate::raw_defaults::Resolved>,
    pub profiles: Vec<Arc<crate::camera_profiles::CameraProfile>>,
    pub profile_errors: Vec<String>,
    /// Where the Profile menu lists each of `profiles`.
    pub profile_groups: crate::camera_profiles::Groups,
    /// The file as it was before the decoded image was made from it (the loader's
    /// reading, not the header's): what AI Denoise's result and an export of it must be
    /// made from. `None` when not known.
    pub image_file: Option<crate::storage::Identity>,
    /// AI Denoise's result for the decoded image and what the Detail panel says of it.
    pub ai: AiDenoisePhoto,
    /// AI Upscale's result for the decoded image and what the Detail panel says of it.
    pub ai_upscale: AiUpscalePhoto,
    /// The Auto estimate for this photo; dropping it with the document cancels it.
    pub auto: Task,
    /// Point Color's dropper sampling the photo, off the UI thread.
    pub point_color_pick: Task,
    /// The Targeted Adjustment Tool sampling the photo where a drag started.
    pub targeted_pick: Task,
    /// Infrared Dust Removal healing the photo, off the UI thread, for a range
    /// sample that found it not yet healed at its sensitivity, and that threshold.
    pub infrared_heal: Task,
    pub infrared_heal_for: Option<u32>,
    /// AI Film Dust Removal running detection off the UI thread, with its tile
    /// progress and last error message.
    pub film_dust_detect: Task,
    pub film_dust_progress: Option<Arc<crate::app::develop::film_dust::DetectProgress>>,
    pub film_dust_error: Option<String>,
    /// Whether removal was on when the detection under way started. Its result
    /// turns removal on, so one that started with it on is dropped when the edit
    /// has it off by then: the switch, Undo or History turned it off meanwhile.
    pub film_dust_detect_on: bool,
    /// The load ([`Self::load_id`]) of the photo the model was asked for, while it
    /// waited for it with removal on and nothing detected: detection starts once
    /// it is installed, on that photo alone, its full image arriving meanwhile or
    /// not. Cleared when the download or the detection is cancelled or removal is
    /// switched off, so an install never starts a detection nobody asked for.
    pub film_dust_detect_after_install: Option<u64>,
    /// AI Film Dust Removal healing the photo off the UI thread when no render has
    /// produced the current sensitivity's regions yet.
    pub film_dust_heal: Task,
    /// Depth Range monocular depth estimation running off the UI thread.
    pub depth_generate: Task,
    pub film_dust_heal_for: Option<(Option<u32>, crate::develop::retouch::film_dust::ApplyKey)>,
    /// Non-cancelled failure from the last background AI film dust heal, keyed by
    /// `(ir_key, film_dust_key)` so a missing/corrupt asset stops retrying.
    pub film_dust_heal_failed: Option<(
        (Option<u32>, crate::develop::retouch::film_dust::ApplyKey),
        String,
    )>,
    /// What the running estimate measures: the recipe without the settings Auto sets.
    pub auto_input: Option<Recipe>,
    /// The recipe as Auto last left it; while it is unchanged, Auto has nothing to do.
    pub auto_applied: Option<Recipe>,
    /// The last Auto tone estimate computed for the current image and its basis
    /// ([`crate::develop::auto_tone_basis`]), so Auto or a Shift-double-click again
    /// with the same basis skips measuring the photo. The estimate still arrives as
    /// [`crate::app::worker::Event::Auto`], applied via the editor's change path.
    pub auto_tone_cache: Option<(Recipe, crate::develop::AutoTone)>,
    /// Incremented whenever [`Self::set_image`] installs a new image, and captured when
    /// an Auto job starts, so an estimate from an earlier decode (such as half-size) is
    /// not cached against a later one.
    pub image_generation: u64,
    pub auto_started_image: Option<u64>,
    /// The recipe Auto-in-effect last answered for, and its answer, so the
    /// Basic panel does not rebuild what Auto measures on every frame.
    pub auto_effect: std::cell::RefCell<Option<(Recipe, bool)>>,
    /// The Transform panel's Upright analysis for this photo.
    pub upright: Task,
    /// The Crop panel's Auto straighten analysis for this photo.
    pub straighten: Task,
    /// Profile → Fit Camera Look for this photo.
    pub camera_look: Task,
    /// The camera thumbnail view's CPU image for this photo, or why there is none, once read.
    pub camera_thumbnail: Option<Result<CameraThumbnail, String>>,
    pub camera_thumbnail_task: Task,
}

/// Where a photo's edit in Develop started from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditOrigin {
    /// No edit: the raw defaults, which follow Preferences until it is edited.
    #[default]
    Defaults,
    /// The catalog's RAWmakase edit.
    Saved,
    /// The photo's Lightroom edit, converted from Adobe Default.
    Lightroom,
}

/// What the latest render showed: the whole photo, or a 1:1 region of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TextureMode {
    #[default]
    Whole,
    Region([u32; 4]),
}

/// A recipe's quarter turns and flips, as the photo is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Orientation {
    pub turns: u8,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Orientation {
    pub fn of(r: &Recipe) -> Self {
        Self {
            turns: r.rotation,
            flip_x: r.flip_x,
            flip_y: r.flip_y,
        }
    }
    /// The clockwise quarter turns, as the photo is shown, from `self` to `now`;
    /// None when the flips differ too.
    pub fn turns_to(self, now: Self) -> Option<u8> {
        if (self.flip_x, self.flip_y) != (now.flip_x, now.flip_y) {
            return None;
        }
        let turns = (now.turns + 4 - self.turns % 4) % 4;
        // The flips apply after the turns: under a single mirror a turn of the
        // recorded photo shows the other way round.
        Some(if now.flip_x != now.flip_y {
            (4 - turns) % 4
        } else {
            turns
        })
    }
}

/// What a render was asked for, which its result is shown with.
#[derive(Clone)]
pub struct Pending {
    /// The render is of the photo's full-size image, not of its half-size draft.
    pub full_size: bool,
    /// What the pixels are rendered with, Visualize Range included, so a picker
    /// never takes a gray preview for the photo.
    pub recipe: Option<Recipe>,
    pub mode: TextureMode,
    /// The size of the (cropped) photo whose pixels a region counts.
    pub frame: [u32; 2],
    pub crop: [f32; 4],
    /// The AI Denoise result the render was given.
    pub ai: RenderedAi,
    /// A slider's Alt view ([`AltView`]): not the photo, so it must not overwrite
    /// the edit's vectorscope or samples.
    pub alt_view: bool,
    /// Whether the render's histogram is the edit's: all but a Sharpening view's and
    /// an HDR master's threshold view's. A threshold view's of the SDR rendition is the
    /// photo it replaces, judged from the render it shows; an HDR master's comes
    /// unjudged, as the HDR histogram measures the master apart.
    pub measures: bool,
    /// A slider's threshold view of the HDR master, and how it judged it, which
    /// follows the display's headroom as the master does.
    pub threshold_hdr: Option<(crate::rendered::ClipSide, crate::develop::HdrThreshold)>,
    /// The clipping warnings the render draws into its SDR frame (`Editor::sdr_clipping`).
    pub clipping: crate::rendered::ClipOverlay,
}

/// What a slider held with Alt (Option) shows in place of the photo, as in
/// Lightroom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltView {
    /// A Sharpening slider's grayscale view.
    Sharpening(crate::develop::sharpening::SharpeningPreview),
    /// A Basic tone slider's threshold view of one end of the range
    /// ([`crate::app::develop::clipping::threshold_side`]).
    Threshold(crate::rendered::ClipSide),
}

impl Default for Pending {
    fn default() -> Self {
        Self {
            full_size: false,
            recipe: None,
            mode: TextureMode::Whole,
            frame: [1, 1],
            crop: [0., 0., 1., 1.],
            ai: RenderedAi::None,
            alt_view: false,
            measures: true,
            threshold_hdr: None,
            clipping: crate::rendered::ClipOverlay::NONE,
        }
    }
}

/// The AI Denoise result a render was given: none, the tiles done so far, or the
/// final one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderedAi {
    None,
    Partial,
    Complete,
}

/// The document, photo, region and size a render shows.
pub struct RenderView {
    pub image: std::sync::Weak<CameraImage>,
    pub path: Option<PathBuf>,
    pub photo: Option<PhotoId>,
    pub region: Option<[u32; 4]>,
    pub max_edge: u32,
}

impl RenderView {
    pub fn same(&self, other: &Self) -> bool {
        self.same_photo(other) && self.region == other.region
    }
    /// The same view panned at 100% or more: only the region it shows moved.
    pub fn panned(&self, other: &Self) -> bool {
        self.same_photo(other) && self.region.is_some() && other.region.is_some()
    }
    fn same_photo(&self, other: &Self) -> bool {
        self.image.ptr_eq(&other.image)
            && self.path == other.path
            && self.photo == other.photo
            && self.max_edge == other.max_edge
    }
}

/// The crop, geometry and lens-distortion settings that decide which scan pixels
/// [`crate::develop::auto_negative`] and [`crate::develop::ColorSpread::for_recipe`]
/// sample.
#[derive(Clone, Debug, PartialEq)]
pub struct NegativeFrame {
    crop: [f32; 4],
    rotation: u8,
    straighten: f32,
    constrain_crop: bool,
    flip_x: bool,
    flip_y: bool,
    transform: crate::model::transform::Transform,
    upright: crate::model::transform::Upright,
    lens_builtin: bool,
    lens_file_correction: bool,
    lens_profile: bool,
    lens_profile_choice: crate::lens::choice::LensProfileChoice,
    lens_distortion: f32,
    lens_manual_distortion: f32,
    lens_ca: bool,
    lens_panel: crate::model::panels::PanelState,
    transform_panel: crate::model::panels::PanelState,
}

impl NegativeFrame {
    pub fn of(r: &Recipe) -> Self {
        Self {
            crop: r.crop,
            rotation: r.rotation,
            straighten: r.straighten,
            constrain_crop: r.constrain_crop,
            flip_x: r.flip_x,
            flip_y: r.flip_y,
            transform: r.transform,
            upright: r.upright.clone(),
            lens_builtin: r.lens_builtin,
            lens_file_correction: r.lens_file_correction,
            lens_profile: r.lens_profile,
            lens_profile_choice: r.lens_profile_choice.clone(),
            lens_distortion: r.lens_distortion,
            lens_manual_distortion: r.lens_manual_distortion,
            lens_ca: r.lens_ca,
            lens_panel: r.panels.state(crate::model::panels::Panel::LensCorrections),
            transform_panel: r.panels.state(crate::model::panels::Panel::Transform),
        }
    }
}

/// Where the Negative panel's Auto found part of the film holder: the photo's load,
/// the crop/geometry it measured and the conversion it set.
#[derive(Clone, Debug, PartialEq)]
pub struct NegativeHolder {
    load: u64,
    frame: NegativeFrame,
    conversion: crate::model::negative::NegativeConversion,
}

impl NegativeHolder {
    pub fn new(
        load: u64,
        r: &Recipe,
        conversion: crate::model::negative::NegativeConversion,
    ) -> Self {
        Self {
            load,
            frame: NegativeFrame::of(r),
            conversion,
        }
    }
    /// Whether the note still speaks of the photo loaded as `load`, edited as `r`: the
    /// same photo, crop/geometry and conversion as Auto measured. Undoing that Auto,
    /// another film base, a pasted conversion, or changing crop/straighten/rotation/
    /// transform/lens distortion ends it.
    pub fn holds(&self, load: u64, r: &Recipe) -> bool {
        self.load == load
            && self.frame == NegativeFrame::of(r)
            && r.negative.as_ref() == Some(&self.conversion)
    }
}

impl Document {
    /// No photo open, with the edit keeping its changes for the editor's one
    /// undo log across Library and Develop.
    pub fn with_undo_log() -> Self {
        Self {
            edit: crate::edit_session::EditSession::with_undo_log(sequence),
            ..Self::default()
        }
    }
    /// Follows the open photo's file to `path`, where a synchronization
    /// found it moved and verified, keeping the edit, its History and
    /// whether it still needs saving; a save that failed on the old path is
    /// tried again on the new one.
    pub fn relink(&mut self, path: PathBuf) {
        // Opened from its editable preview with nothing at the new path either
        // (its folder moved, say), the recorded identity stays what saves are
        // checked against.
        let recorded = self
            .from
            .editable_preview()
            .filter(|_| crate::edits::Original::is_absent(&path))
            .map(|copy| copy.original.clone());
        self.file = crate::storage::Identity::read(&path).ok().or(recorded);
        self.path = Some(path);
        self.edit.retry_save_now();
    }
    /// What the open photo's edit is loaded and saved against: its file at
    /// `path`, and for a photo opened from its editable preview, the identity
    /// the catalog recorded for the copy, which stands in for the file only
    /// while nothing is at `path` ([`crate::edits::Original`]).
    pub fn original<'a>(&'a self, path: &'a std::path::Path) -> crate::edits::Original<'a> {
        match self.from.editable_preview() {
            Some(copy) => crate::edits::Original::recorded(path, &copy.original),
            None => crate::edits::Original::file(path),
        }
    }
    /// Whether the photo was opened from its editable preview.
    pub fn opened_from_copy(&self) -> bool {
        self.from.editable_preview().is_some()
    }
    /// Stands in for opening the file at `path`: its path and its identity as
    /// read now, which saves are checked against.
    #[cfg(any(test, feature = "test-support"))]
    pub fn opened_at(&mut self, path: PathBuf) {
        self.file = crate::storage::Identity::read(&path).ok();
        self.path = Some(path);
    }
    /// Opens the document of catalog photo `photo` (or of a file outside the catalog,
    /// with none) and starts its load: what earlier loads bring no longer counts.
    pub fn open(&mut self, photo: Option<PhotoId>) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        self.replace(photo);
        self.load_started = Some(std::time::Instant::now());
        self.load.start()
    }
    /// Closes the document: its load no longer counts, and no photo is open.
    pub fn close(&mut self) {
        self.load.invalidate();
        self.replace(None);
    }
    /// What the load under way brings no longer counts; the document stays, its edit,
    /// History and save state with it (to save it on quitting, or to open it again where
    /// its file moved).
    pub fn invalidate_load(&mut self) {
        self.load.invalidate();
    }
    /// The latest load's id, which its results carry.
    pub fn load_id(&self) -> u64 {
        self.load.id()
    }
    /// Whether the latest load is still under way.
    pub fn loading(&self) -> bool {
        self.load.is_running()
    }
    /// Whether a result of load `id` still counts.
    #[cfg(any(test, feature = "test-support"))]
    pub fn load_counts(&self, id: u64) -> bool {
        self.load.counts(id)
    }
    /// Load `id` is done (its first image arrived, or it failed); a later one's results
    /// still count.
    pub fn finish_load(&mut self, id: u64) {
        self.load.finish(id);
    }
    /// A fresh document for `photo`, its load kept, so the next one's id follows on,
    /// and its edit still keeping the undo log if it kept one.
    fn replace(&mut self, catalog_photo: Option<PhotoId>) {
        let load = std::mem::take(&mut self.load);
        let edit = self.edit.fresh();
        *self = Self {
            catalog_photo,
            load,
            edit,
            ..Default::default()
        };
    }
    /// For tests: a fresh document for `catalog_photo`, with no load started.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reset(&mut self, catalog_photo: Option<PhotoId>) {
        self.replace(catalog_photo);
    }
    /// How long the current open has been waiting for its first live render.
    pub fn load_elapsed(&self) -> Option<std::time::Duration> {
        self.load_started.map(|started| started.elapsed())
    }
    /// For tests: overrides when the current open started.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_load_started(&mut self, started: std::time::Instant) {
        self.load_started = Some(started);
    }
    /// For tests: starts a load for the document as it is.
    #[cfg(any(test, feature = "test-support"))]
    pub fn start_load(&mut self) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        self.load_started = Some(std::time::Instant::now());
        self.load.start()
    }
    pub fn full(&self) -> Option<&Arc<CameraImage>> {
        self.image.as_ref()
    }
    /// The image analyses that need the photo at its largest run on: the
    /// full-size image, or the editable preview a photo opened from (reduced,
    /// and final, with nothing larger after it). `None` while only an
    /// original's half-size draft is here.
    pub fn largest(&self) -> Option<&Arc<CameraImage>> {
        self.full().filter(|im| !im.fast || self.opened_from_copy())
    }
    /// What applying XMP or Lightroom settings measures for Auto, on the full-size
    /// image when it is decoded.
    pub fn measures(&self) -> Option<crate::develop::Measures<'_>> {
        self.full()
            .map(|image| crate::develop::Measures(image.as_ref()))
    }
    pub fn set_image(&mut self, full: Arc<CameraImage>) {
        self.image = Some(full);
        self.image_generation += 1;
        self.auto_tone_cache = None;
        self.color_spread = Default::default();
        // A result belongs to the image it was made for, as does the file it came from.
        self.ai = Default::default();
        self.ai_upscale = Default::default();
        self.image_file = None;
        // As does a heal for a range sample: the new image is healed on its own.
        self.infrared_heal.invalidate();
        self.infrared_heal_for = None;
        self.film_dust_detect.invalidate();
        self.film_dust_progress = None;
        self.film_dust_error = None;
        self.film_dust_detect_on = false;
        self.film_dust_heal.invalidate();
        self.film_dust_heal_for = None;
        self.film_dust_heal_failed = None;
        self.depth_generate.invalidate();
    }
    /// The AI Denoise source a render of `image` with `setting` uses: the latest result,
    /// partial or final, when the setting renders AI Denoise and `image` is this
    /// document's own (never another photo's, such as Reference View's).
    pub fn ai_source(
        &self,
        image: &Arc<CameraImage>,
        setting: &crate::model::ai_denoise::AiDenoise,
    ) -> Option<crate::develop::AiSource> {
        let own = self.image.as_ref().is_some_and(|i| Arc::ptr_eq(i, image));
        (own && setting.renders())
            .then(|| self.ai.source().cloned())
            .flatten()
    }
    /// The active AI source (AI Denoise or AI Upscale) for `image` under `recipe`,
    /// when `image` is this document's own decoded photo.
    pub fn ai_source_for(
        &self,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
    ) -> Option<crate::develop::AiSource> {
        let own = self.image.as_ref().is_some_and(|i| Arc::ptr_eq(i, image));
        if !own {
            return None;
        }
        let rendered = recipe.resolved(&image.metadata);
        if rendered.ai_upscale.renders() {
            return self.ai_upscale.source().cloned();
        }
        if rendered.ai_denoise.renders() {
            return self.ai.source().cloned();
        }
        None
    }
    /// How the decoded photo's colors spread, through its edit's conversion and crop,
    /// once it is decoded.
    pub fn color_spread(&self) -> Option<crate::develop::ColorSpread> {
        self.colors().spread(self.edit.recipe())
    }
    /// What the photo's colors are measured from, borrowed so a panel can
    /// measure them only when it needs them.
    pub fn colors(&self) -> PhotoColorSource<'_> {
        PhotoColorSource {
            image: self.image.as_ref(),
            spread: &self.color_spread,
            metadata: self.metadata.as_ref(),
        }
    }
}

/// A Treatment asked for while the photo decodes, and the recipe it was asked for:
/// once the recipe changes otherwise (Reset, Undo, a preset), the request lapses.
#[derive(Clone)]
pub struct PendingTreatment {
    pub treatment: crate::model::recipe::Treatment,
    pub recipe: Recipe,
}

/// The decoded photo and its measured colors, for Auto black & white.
#[derive(Clone, Copy)]
pub struct PhotoColorSource<'a> {
    image: Option<&'a Arc<CameraImage>>,
    spread: &'a ColorSpreadCell,
    pub metadata: Option<&'a Metadata>,
}

impl PhotoColorSource<'_> {
    /// How the photo's colors spread for `r`, measured on first use once it is decoded,
    /// and again when a negative conversion or its crop/geometry changes.
    pub fn spread(&self, r: &Recipe) -> Option<crate::develop::ColorSpread> {
        let im = self.image?;
        let key = r
            .negative
            .as_ref()
            .map(|n| (n.clone(), NegativeFrame::of(r)));
        let mut cell = self.spread.borrow_mut();
        if let Some((measured, spread)) = &*cell
            && *measured == key
        {
            return Some(*spread);
        }
        let spread = crate::develop::ColorSpread::for_recipe(im, r);
        *cell = Some((key, spread));
        Some(spread)
    }
}

/// The photo's color spread and the negative conversion + crop/geometry it was measured
/// through (`None` when no negative conversion is active).
type ColorSpreadCell = std::cell::RefCell<
    Option<(
        Option<(crate::model::negative::NegativeConversion, NegativeFrame)>,
        crate::develop::ColorSpread,
    )>,
>;

#[cfg(test)]
mod infrared_heal_tests {
    use super::*;

    fn image() -> Arc<CameraImage> {
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]].into(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }

    /// Another image in place of the one a range sample's heal was started for
    /// cancels that heal and forgets what it was for, so a sample of the new image
    /// at the same sensitivity starts its own.
    #[test]
    fn a_new_image_cancels_the_last_ones_heal() {
        let mut document = Document::default();
        document.set_image(image());
        let (generation, cancel) = document.infrared_heal.start();
        document.infrared_heal_for = Some(7);
        document.set_image(image());
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!document.infrared_heal.is_running());
        assert!(!document.infrared_heal.counts(generation));
        assert_eq!(document.infrared_heal_for, None);
    }
}
