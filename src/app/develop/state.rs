//! State owned by the preview and viewport, re-exporting the headless
//! [`Document`] and render-metadata types from [`super::document`].
pub(in crate::app) use super::document::{
    AltView, Document, EditOrigin, NegativeHolder, Orientation, Pending, PendingTreatment,
    PhotoColorSource, RenderView, RenderedAi, TextureMode,
};
use crate::catalog::PhotoId;
use crate::model::recipe::Recipe;
use eframe::egui::{self, Vec2};
use std::{path::PathBuf, sync::Arc};

/// An HDR master's preview registered with `egui` and backed by an owned GPU lease.
#[derive(Clone)]
pub(in crate::app) struct PresentedHdr {
    pub id: egui::TextureId,
    #[allow(dead_code)]
    pub size: [usize; 2],
    pub headroom: f32,
    /// The clipping warning's and Visualize HDR's marks drawn into it, if any.
    pub marks: Option<crate::develop::HdrMarks>,
    /// Keeps the HDR pooled texture leased while displayed.
    _lease: Option<crate::app::shell::presentation::PresentedLease>,
}
impl PresentedHdr {
    /// What it was presented for: its headroom and the marks drawn into it.
    pub(in crate::app) fn job(&self) -> crate::app::worker::HdrJob {
        crate::app::worker::HdrJob {
            headroom: self.headroom,
            marks: self.marks,
        }
    }
    pub(in crate::app) fn from_lease(
        lease: crate::app::shell::presentation::PresentedLease,
        headroom: f32,
        marks: Option<crate::develop::HdrMarks>,
    ) -> Self {
        Self {
            id: lease.id,
            size: lease.size,
            headroom,
            marks,
            _lease: Some(lease),
        }
    }
    #[cfg(test)]
    pub(in crate::app) fn synthetic(
        id: egui::TextureId,
        size: [usize; 2],
        headroom: f32,
        marks: Option<crate::develop::HdrMarks>,
    ) -> Self {
        Self {
            id,
            size,
            headroom,
            marks,
            _lease: None,
        }
    }
}
/// A texture the viewport draws: uploaded through egui, or presented by the GPU
/// renderer into a leased pooled texture registered with the presentation adapter.
#[derive(Clone)]
pub(in crate::app) struct Picture {
    id: egui::TextureId,
    size: [usize; 2],
    /// Keeps an uploaded texture alive; `None` for GPU-presented leases.
    handle: Option<egui::TextureHandle>,
    /// Keeps a GPU-presented texture leased while this `Picture` is displayed so
    /// the engine's presenter never overwrites it while in use.
    _lease: Option<crate::app::shell::presentation::PresentedLease>,
    /// The HDR master's preview of the same view, presented with it on the GPU.
    hdr: Option<PresentedHdr>,
    /// The quarter turns and flips it was rendered with, when known: until a
    /// render for a turned photo lands, it is drawn turned with the photo.
    pub(in crate::app) orientation: Option<Orientation>,
}
impl Picture {
    /// A GPU-presented texture backed by an owned [`crate::app::shell::presentation::PresentedLease`].
    pub(in crate::app) fn presented_lease(
        lease: crate::app::shell::presentation::PresentedLease,
        hdr: Option<PresentedHdr>,
    ) -> Self {
        Self {
            id: lease.id,
            size: lease.size,
            handle: None,
            _lease: Some(lease),
            hdr,
            orientation: None,
        }
    }
    #[cfg(test)]
    pub(in crate::app) fn presented(id: egui::TextureId, size: [usize; 2]) -> Self {
        Self {
            id,
            size,
            handle: None,
            _lease: None,
            hdr: None,
            orientation: None,
        }
    }
    /// As [`Self::presented`], with the HDR master's preview presented with it.
    #[cfg(test)]
    pub(in crate::app) fn presented_with(
        id: egui::TextureId,
        size: [usize; 2],
        hdr: Option<PresentedHdr>,
    ) -> Self {
        Self {
            hdr,
            ..Self::presented(id, size)
        }
    }
    pub(in crate::app) fn id(&self) -> egui::TextureId {
        self.id
    }
    /// The HDR master's preview presented with this picture, if any.
    pub(in crate::app) fn hdr(&self) -> Option<&PresentedHdr> {
        self.hdr.as_ref()
    }
    pub(in crate::app) fn size_vec2(&self) -> Vec2 {
        Vec2::new(self.size[0] as f32, self.size[1] as f32)
    }
    /// Shows `image` in `slot`, sampled smoothly, reusing its uploaded texture
    /// when it has one.
    pub(in crate::app) fn upload(
        slot: &mut Option<Picture>,
        ctx: &egui::Context,
        name: &str,
        image: egui::ColorImage,
    ) {
        Self::upload_with(slot, ctx, name, image, egui::TextureOptions::LINEAR);
    }
    /// [`Self::upload`], sampled with `options`.
    pub(in crate::app) fn upload_with(
        slot: &mut Option<Picture>,
        ctx: &egui::Context,
        name: &str,
        image: egui::ColorImage,
        options: egui::TextureOptions,
    ) {
        let size = image.size;
        match slot.as_mut().and_then(|p| p.handle.clone()) {
            Some(mut handle) => {
                handle.set(image, options);
                *slot = Some(handle.into());
            }
            None => *slot = Some(ctx.load_texture(name, image, options).into()),
        }
        debug_assert_eq!(slot.as_ref().map(|p| p.size), Some(size));
    }
}
impl From<egui::TextureHandle> for Picture {
    fn from(handle: egui::TextureHandle) -> Self {
        Self {
            id: handle.id(),
            size: handle.size(),
            handle: Some(handle),
            _lease: None,
            hdr: None,
            orientation: None,
        }
    }
}

pub(in crate::app) struct PreviewState {
    pub(in crate::app) task: crate::app::task::Task,
    /// When the viewport first saw a render running ([`Self::rendering`]), in the
    /// interface's seconds, for the bar that says so; None while none runs.
    pub(in crate::app) busy_since: Option<f64>,
    /// The last whole-photo render, always drawn so zooming never shows a gap.
    pub(in crate::app) texture: Option<Picture>,
    /// The threshold view of the HDR master the last frame to land shows
    /// ([`Pending::threshold_hdr`]), which the Basic panel's note names.
    pub(in crate::app) shown_threshold_hdr:
        Option<(crate::rendered::ClipSide, crate::develop::HdrThreshold)>,
    /// Whether `texture` is a slider's Alt view rather than the photo: the first
    /// region of the photo to land over it lets it go, as zoomed in nothing else
    /// would replace it.
    pub(in crate::app) texture_alt_view: bool,
    /// The clipping warnings drawn into `texture`'s SDR frame, which the HDR overlay
    /// isn't drawn over (`Editor::cpu_overlay_needed`).
    pub(in crate::app) texture_clipping: crate::rendered::ClipOverlay,
    /// The last 100% region render, drawn over `texture` while `mode` is a region.
    pub(in crate::app) region: Option<Picture>,
    /// Whether `region` is a slider's Alt view rather than the photo.
    pub(in crate::app) region_alt_view: bool,
    /// As `texture_clipping`, for `region`.
    pub(in crate::app) region_clipping: crate::rendered::ClipOverlay,
    /// The photo's last render failed and no frame has landed since: what the canvas
    /// says when it has nothing to show (`Editor::placeholder_failure`).
    pub(in crate::app) failed: bool,
    /// Small copy of the last whole-photo render for the minimap.
    pub(in crate::app) navigator: Option<Picture>,
    pub(in crate::app) histogram: crate::rendered::Histogram,
    /// The whole photo's latest frame for the vectorscope, while it shows: with the
    /// histogram, of the last whole-photo render, or at 100% of the whole photo's.
    pub(in crate::app) scope: Option<crate::app::develop::vectorscope::Frame>,
    /// The shown pixels of `texture` and `region` while an eyedropper's loupe or
    /// the readout reads them.
    pub(in crate::app) samples: Option<image::RgbImage>,
    pub(in crate::app) region_samples: Option<image::RgbImage>,
    /// Whether renders keep their samples: while a loupe or the readout reads them.
    pub(in crate::app) samples_requested: bool,
    /// The recipe the shown samples were rendered with.
    pub(in crate::app) samples_recipe: Option<Recipe>,
    /// What the latest render was asked for, applied to its result when it lands.
    pub(in crate::app) pending: Pending,
    /// Captured `(render_id, filters_gen, resolved_filters)` for the latest submitted
    /// After render so its completed thumbnail is tagged with the exact filter plan
    /// that produced those pixels (never re-resolved after a mid-render reload).
    pub(in crate::app) submitted_filters:
        Option<(u64, u64, Arc<crate::develop::filters::ResolvedFilters>)>,
    /// Earlier renders an edit let finish (see `Task::supersede`), oldest first: those
    /// the renderer took, as one it replaced before taking it never reports
    /// (`replaced`).
    pub(in crate::app) overtaken: std::collections::VecDeque<(u64, Pending)>,
    /// The render whose result is shown, so an earlier one landing late is not.
    pub(in crate::app) shown: u64,
    /// What the latest render shows: an edit lets the running render finish only
    /// when it is still the same.
    pub(in crate::app) last_view: Option<RenderView>,
    pub(in crate::app) status: String,
    pub(in crate::app) last_fit_edge: u32,
    pub(in crate::app) last_region: Option<[u32; 4]>,
    /// The HDR master's GPU preview the last render of the edit asked for
    /// (`RenderJob::hdr`): when what is due changes, it renders again.
    pub(in crate::app) last_hdr: Option<crate::app::worker::HdrJob>,
    pub(in crate::app) mode: TextureMode,
    /// The size of the (cropped) photo whose pixels the region in `mode` counts.
    /// A region rendered from a RAW's half-size draft counts the draft's, and is
    /// placed by them after the full-size image replaces the draft, until a
    /// render of that lands.
    pub(in crate::app) region_frame: [u32; 2],
    /// The crop `texture` was rendered with, when known: until a render for a new
    /// crop lands, the old one is placed where its crop sits instead of stretched.
    pub(in crate::app) crop: Option<[f32; 4]>,
    /// The Straighten angle `texture` was rendered with, in degrees, when known: in the
    /// Crop tool, until a render for a new angle lands, the old one is drawn turned to
    /// it, so turning the photo follows the pointer smoothly.
    pub(in crate::app) straighten: Option<f32>,
    /// The Straighten angle `region` was rendered with, in degrees, when known: one
    /// at another angle is not drawn over the whole render turned to this one.
    pub(in crate::app) region_straighten: Option<f32>,
    /// The orientation of the edit the photo opened with, which the Library
    /// thumbnail the minimap shows without a navigator was made from.
    pub(in crate::app) opened_orientation: Option<Orientation>,
    /// The edit the photo's Library thumbnail was last made from or asked for
    /// with, when known: the edit opened, Develop's latest render of it, or
    /// what the Library was asked to render while the Crop tool was open.
    pub(in crate::app) library_thumbnail: Option<crate::model::recipe::Recipe>,
    /// True when a whole-photo render deferred its 640 px Library thumbnail
    /// during an interactive editing gesture and no subsequent render or
    /// background Library request has caught up yet.
    pub(in crate::app) deferred_library_thumbnail: bool,
    /// Render ID of the latest job that requested a Fit Library thumbnail
    /// (`thumbnail == true` without a photo-replacing overlay), used to avoid
    /// re-scheduling if a GPU `CachedHit::Lease` returns `thumbnail: None`.
    pub(in crate::app) thumbnail_requested: Option<u64>,
    /// The SDR rendition mode and AI source submitted with each pending or
    /// overtaken render ID, so vectorscope frames record the exact rendition
    /// context that produced their pixels.
    pub(in crate::app) sdr_renditions: Vec<(
        u64,
        crate::model::hdr::SdrRenditionMode,
        Option<crate::develop::AiSource>,
    )>,
    /// What a held slider label shows in place of the edit.
    pub(in crate::app) peek: crate::app::develop::peek::Peek,
    /// Before's render, while it shows beside the edit.
    pub(in crate::app) before: crate::app::develop::before_after::SidePreview,
    /// The reference photo's render, while its panel shows. Kept from photo to
    /// photo, as the reference stays.
    pub(in crate::app) reference: crate::app::develop::before_after::SidePreview,
    /// The magnifier's render, while it is shown.
    pub(in crate::app) magnifier: crate::app::view::magnifier::MagnifierPreview,
    /// Before's magnifier render, when Before shows a lens beside or instead
    /// of After.
    pub(in crate::app) before_magnifier: crate::app::view::magnifier::MagnifierPreview,
    /// Whether the active RAW is still decoding full resolution after an
    /// interim half-size `Event::Ready` finished the initial load task.
    pub(in crate::app) refining_full: bool,
    /// The photo's stored Standard preview, shown while it opens until the
    /// first live render; nothing else reads it.
    pub(in crate::app) stand_in: Option<Picture>,
    /// `texture` is the camera's embedded JPEG, not a render.
    pub(in crate::app) embedded: bool,
    /// Uploaded `egui` texture for `Document::camera_thumbnail`.
    pub(in crate::app) camera_thumbnail_texture:
        Option<crate::app::develop::camera_thumbnail::ThumbnailTexture>,
}
impl Default for PreviewState {
    fn default() -> Self {
        Self {
            task: Default::default(),
            busy_since: None,
            texture: None,
            texture_alt_view: false,
            texture_clipping: crate::rendered::ClipOverlay::NONE,
            shown_threshold_hdr: None,
            region: None,
            region_alt_view: false,
            region_clipping: crate::rendered::ClipOverlay::NONE,
            failed: false,
            navigator: None,
            histogram: crate::rendered::Histogram::EMPTY,
            scope: None,
            samples: None,
            region_samples: None,
            samples_requested: false,
            samples_recipe: None,
            pending: Pending::default(),
            submitted_filters: None,
            overtaken: Default::default(),
            shown: 0,
            last_view: None,
            status: String::new(),
            last_fit_edge: 0,
            last_region: None,
            last_hdr: None,
            mode: TextureMode::Whole,
            region_frame: [1, 1],
            crop: None,
            straighten: None,
            region_straighten: None,
            opened_orientation: None,
            library_thumbnail: None,
            deferred_library_thumbnail: false,
            thumbnail_requested: None,
            sdr_renditions: Vec::new(),
            peek: Default::default(),
            before: Default::default(),
            reference: Default::default(),
            magnifier: Default::default(),
            before_magnifier: Default::default(),
            refining_full: false,
            stand_in: None,
            embedded: false,
            camera_thumbnail_texture: None,
        }
    }
}

/// The tool that owns clicks and drags on the photo, as in Lightroom's tool strip.
/// Only one is active; activating one closes the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Tool {
    #[default]
    None,
    Crop,
    WhiteBalance,
    /// Defringe's Fringe Color Selector.
    Defringe,
    /// Point Color's dropper, which adds a swatch.
    PointColor,
    /// The Negative panel's film base picker.
    FilmBase,
    /// Spot removal: Heal and Clone.
    Remove,
    /// Experimental AI Retouch: extensions' retouch generators (AI Remove,
    /// AI Replace) and the spots they made. On the rail only while an enabled
    /// extension offers one.
    AiRetouch,
    /// Red Eye Correction.
    RedEye,
    Mask,
    /// The Transform panel's Guided Upright tool.
    Guided,
    /// The Targeted Adjustment Tool of the Tone Curve, the Color Mixer or B&W.
    Targeted(crate::develop::targeted::Target),
}
/// The tool open, kept where only [`ViewState`]'s methods reach it, and
/// how many times a tool was taken up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ToolSlot {
    tool: Tool,
    taken: u64,
}
/// The Color Mixer's tabs, as in Lightroom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum MixerTab {
    #[default]
    Mixer,
    PointColor,
}
/// Point Color's panel: the selected swatch and the view options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct PointColorView {
    pub(in crate::app) selected: Option<usize>,
    /// Visualize Range: the selected swatch's selection in color, the rest gray.
    pub(in crate::app) visualize: bool,
    /// The Hue, Saturation and Luminance range controls are shown.
    pub(in crate::app) ranges: bool,
}
/// The view modes a render depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct RenderModes {
    pub(in crate::app) crop: bool,
    pub(in crate::app) clipping: crate::rendered::ClipOverlay,
    pub(in crate::app) sdr_clipping: crate::rendered::ClipOverlay,
    pub(in crate::app) compare: crate::app::develop::before_after::Compare,
    pub(in crate::app) before_match_lens_profile: bool,
    pub(in crate::app) zoom: bool,
    /// The swatch Point Color's Visualize Range shows.
    pub(in crate::app) visualized: Option<(Option<usize>, usize)>,
}

/// How long a new zoom level takes to ease in, in seconds.
const ZOOM_EASE: f64 = 0.22;

pub(in crate::app) struct ViewState {
    /// Fit or a zoom level, and where; Develop's and the Library's.
    pub(in crate::app) zoom: crate::app::view::navigator::Zoom,
    /// Aperture's Loupe over the fitted photo in Develop.
    pub(in crate::app) magnifier: crate::app::view::magnifier::Magnifier,
    /// What Develop remembers for its magnifier across Before/After and
    /// Reference View.
    pub(in crate::app) develop_magnifier: crate::app::view::magnifier::DevelopMagnifier,
    /// The corner the minimap sits in while zoomed in, kept across launches.
    pub(in crate::app) minimap: crate::app::view::minimap::Minimap,
    /// The size, in pixels, of the area the edit is shown in: the viewport, or its
    /// half beside Before.
    pub(in crate::app) viewport: Vec2,
    /// Before alone or beside the edit.
    pub(in crate::app) compare: crate::app::develop::before_after::Compare,
    /// Whether Develop shows the histogram above its panels.
    pub(in crate::app) histogram_shown: bool,
    /// The view Before was last shown in, alone, side by side or split, which
    /// the toolbar's Before shows it in again; Before alone at first.
    pub(in crate::app) before_view: crate::app::develop::before_after::Compare,
    /// Whether Before/After views apply After's rendered lens profile
    /// corrections to Before for display; off by default, saved in the session.
    pub(in crate::app) before_match_lens_profile: bool,
    /// Before shown while the toolbar's Before button is held: what showed
    /// before the press, and when it was pressed, in egui's seconds.
    pub(in crate::app) before_peek: Option<(crate::app::develop::before_after::Compare, f64)>,
    /// The histogram's clipping warnings.
    pub(in crate::app) clipping: crate::app::develop::clipping::ClippingView,
    /// The view of the slider held with Alt, shown in place of the photo only
    /// while it stays held.
    pub(in crate::app) alt_view: Option<AltView>,
    /// The vectorscope under the histogram: whether it shows, and how.
    pub(in crate::app) vectorscope: crate::app::develop::vectorscope::VectorscopeView,
    /// The open photo's and the reference's sample points, which the
    /// vectorscope marks.
    pub(in crate::app) sample_points: crate::app::develop::sample_points::SamplePoints,
    /// The RGB values under the pointer, shown under the histogram.
    pub(in crate::app) readout: crate::app::develop::readout::Readout,
    /// A drag in the histogram in progress.
    pub(in crate::app) tone_drag: Option<crate::app::develop::panels::tone_drag::ToneDrag>,
    /// The tool open, read with [`ViewState::tool`] and set with
    /// [`ViewState::set_tool`] alone.
    pub(in crate::app) tool_slot: ToolSlot,
    /// Why the film base picker's last click read no base, while it stays open:
    /// the Negative panel says so under it. Any change of tool clears it.
    pub(in crate::app) film_base_refusal: Option<crate::develop::FilmBaseRefusal>,
    /// The Negative panel's last Auto found part of the film holder in the crop: the
    /// panel says so under Levels while that photo, crop and conversion stay
    /// ([`NegativeHolder::holds`]). Neither the recipe nor History holds it.
    pub(in crate::app) negative_holder: Option<NegativeHolder>,
    /// A drag on the crop, from the press to the release.
    pub(in crate::app) crop_drag: Option<crate::app::develop::tools::crop_drag::CropDrag>,
    /// A drag outside the crop that turns the photo, from the press to the release.
    pub(in crate::app) crop_turn: Option<crate::app::develop::tools::crop_drag::CropTurn>,
    /// The clicks on the crop, counted to find the double-click that applies it.
    pub(in crate::app) crop_clicks: crate::app::develop::tools::crop_drag::CropClicks,
    /// The aspect this photo's crop is locked to, in the Crop menu's values: the
    /// photo's own ratio (negative), a preset or Custom ratio (positive; its
    /// reciprocal after X), or 0 for unlocked (Free). It is 0 exactly when Free is
    /// the chosen aspect. Gestures ask [`Editor::crop_constraint`], not this.
    ///
    /// [`Editor::crop_constraint`]: crate::app::Editor::crop_constraint
    pub(in crate::app) aspect: f32,
    /// Whether `aspect` was read from this photo's crop since the Crop tool opened.
    pub(in crate::app) aspect_read: bool,
    /// The Crop tool stayed open onto this photo (another one, or the same one
    /// loaded again) rather than being opened on it: reading it never edits it.
    pub(in crate::app) aspect_carried: bool,
    /// The aspect last chosen from the Crop tool's menu; saved in the session.
    /// Free (0) leaves every photo's aspect unlocked; any other choice locks it.
    /// An uncropped photo opens with it only when [`Self::remember_aspect`] is on.
    pub(in crate::app) chosen_aspect: f32,
    /// Preferences > General: opening the Crop tool on an uncropped photo crops it
    /// to [`Self::chosen_aspect`], as Capture One's "Use global aspect ratio" keeps
    /// the last ratio. Off, an uncropped photo shows its own aspect, Original, as
    /// Lightroom's does; saved in the session.
    pub(in crate::app) remember_aspect: bool,
    /// The crop guide overlay; saved in the session.
    pub(in crate::app) crop_guides: crate::app::develop::tools::crop_tool::CropGuides,
    /// When the overlay was last changed; it shows for a moment after, even in Auto.
    pub(in crate::app) crop_guides_changed: Option<std::time::Instant>,
    /// The Crop tool's Straighten ruler.
    pub(in crate::app) ruler: crate::app::develop::tools::crop_tool::Ruler,
    /// Spot removal settings, selection and drag in progress.
    pub(in crate::app) retouch: crate::app::develop::tools::retouch_tool::RetouchTool,
    /// Red Eye Correction's selection, last size and drag in progress.
    pub(in crate::app) red_eye: crate::app::develop::tools::red_eye_tool::RedEyeTool,
    /// Masking panel state.
    pub(in crate::app) masking: crate::app::develop::tools::mask_tool::MaskTool,
    /// The Guided Upright tool's selection, drag and view options.
    pub(in crate::app) guided: crate::app::develop::tools::guided_tool::GuidedTool,
    pub(in crate::app) monitor: crate::app::preferences::monitor::MonitorProfile,
    /// The color behind the photo in Develop and the Loupe; saved in the
    /// session.
    pub(in crate::app) backdrop: crate::app::view::backdrop::Backdrop,
    /// The display profile the system assigns to the window's display.
    pub(in crate::app) system_display: crate::app::preferences::monitor::SystemProbe,
    /// What the window's display can show of HDR now: a view fact, never part of an
    /// edit, read each frame.
    pub(in crate::app) hdr_display: crate::app::shell::display::HdrDisplay,
    /// Whether this frame's photo is due as its HDR master, drawn or still
    /// rendering, which asks the compositor for EDR.
    pub(in crate::app) hdr_shown: bool,
    /// Lightroom's Preview for SDR Display: Develop shows an HDR edit as its SDR
    /// rendition, its histogram and readout too, on an HDR display as well. A view
    /// choice for every photo while RAWmakase runs, never part of an edit.
    pub(in crate::app) sdr_preview: bool,
    /// Lightroom's Visualize HDR: the edit shown is colored by the stop above SDR
    /// white its master reaches. A view choice like [`Self::sdr_preview`].
    pub(in crate::app) visualize_hdr: bool,
    pub(in crate::app) selected_band: usize,
    /// The Color Grading panel's view: 3-Way or one wheel.
    pub(in crate::app) grading: crate::app::develop::panels::color_grading::GradingView,
    pub(in crate::app) selected_curve: usize,
    /// The point curve the curve's menu copied, with its channel (0 is RGB),
    /// for pasting into any channel of any photo while RAWmakase runs. Never
    /// part of an edit.
    pub(in crate::app) copied_curve: Option<(usize, crate::color::curve::ToneCurve)>,
    pub(in crate::app) parametric_curve: bool,
    /// Per-photo state of Tone Curve's `Levels` disclosure (`None` until first
    /// drawn for the open photo, then auto-opened when `levels_was_modified`
    /// transitions from `false` to `true`, without collapsing mid-drag).
    pub(in crate::app) levels_open: Option<bool>,
    pub(in crate::app) levels_was_modified: bool,
    /// Lens Corrections sub-tab: `false` = Profile, `true` = Manual.
    pub(in crate::app) lens_manual: bool,
    pub(in crate::app) mixer_color: bool,
    pub(in crate::app) mixer_adjust: usize,
    /// The Color Mixer's tab: the mixer or Point Color.
    pub(in crate::app) mixer_tab: MixerTab,
    pub(in crate::app) point_color: PointColorView,
    /// A Targeted Adjustment Tool drag in progress.
    pub(in crate::app) targeted: Option<crate::app::develop::tools::targeted_tool::TargetDrag>,
    pub(in crate::app) shortcuts: bool,
    /// The Basic slider the `.` and `,` keys selected for `+` and `-`, named as on
    /// a RAW file (see `basic_keys`); kept across photos and modules.
    pub(in crate::app) selected_setting: Option<crate::model::params::ParameterId>,
    /// Slider Keys: whether it is on, and the letter held.
    pub(in crate::app) slider_keys: crate::app::develop::panels::slider_keys::SliderKeys,
    pub(in crate::app) zoom_key: (bool, f32),
    /// The last level the photo fitted at, which the zoom slider keeps while the
    /// next photo's size is not yet known.
    pub(in crate::app) last_fit: Option<f32>,
    /// When the zoom began to ease to its new level (egui's time, in seconds),
    /// and where the photo was drawn then ([`Self::zoom_eased`]).
    pub(in crate::app) zoom_anim: Option<(f64, egui::Rect)>,
    /// While a pinch goes on, the time (egui's, in seconds) the render for the
    /// level it reached is due. Until then the photo already drawn is scaled:
    /// a render started and cancelled every frame of the pinch kept the GPU
    /// from drawing the frames.
    pub(in crate::app) pinch_render: Option<f64>,
    pub(in crate::app) shown_rect: Option<egui::Rect>,
    /// The clipped Develop photo viewport pane, where pointer drags over the
    /// photo begin without overlapping side panels or toolbars.
    pub(in crate::app) viewport_rect: Option<egui::Rect>,
    /// Where a minimap click or drag is moving the view.
    pub(in crate::app) glide: Option<crate::app::view::navigator::Glide>,
    /// The view modes and overlay last scheduled for rendering, used by
    /// [`crate::app::Editor::reconcile_view`] to schedule a re-render only when
    /// view-only state changed.
    pub(in crate::app) last_scheduled_view: (RenderModes, crate::app::worker::Overlay),
}
impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: Default::default(),
            magnifier: Default::default(),
            develop_magnifier: Default::default(),
            minimap: Default::default(),
            viewport: Vec2::ZERO,
            compare: Default::default(),
            histogram_shown: true,
            before_view: crate::app::develop::before_after::Compare::BeforeOnly,
            before_match_lens_profile: false,
            before_peek: None,
            clipping: Default::default(),
            alt_view: None,
            vectorscope: Default::default(),
            sample_points: Default::default(),
            readout: Default::default(),
            tone_drag: None,
            tool_slot: ToolSlot::default(),
            film_base_refusal: None,
            negative_holder: None,
            crop_drag: None,
            crop_turn: None,
            crop_clicks: Default::default(),
            aspect: crate::edit_session::crop::ORIGINAL,
            aspect_read: false,
            aspect_carried: false,
            remember_aspect: false,
            chosen_aspect: crate::edit_session::crop::ORIGINAL,
            crop_guides: Default::default(),
            crop_guides_changed: None,
            ruler: Default::default(),
            retouch: Default::default(),
            red_eye: Default::default(),
            masking: Default::default(),
            guided: Default::default(),
            monitor: Default::default(),
            backdrop: Default::default(),
            system_display: Default::default(),
            hdr_display: Default::default(),
            hdr_shown: false,
            sdr_preview: false,
            visualize_hdr: false,
            selected_band: 0,
            grading: Default::default(),
            selected_curve: 0,
            copied_curve: None,
            parametric_curve: false,
            levels_open: None,
            levels_was_modified: false,
            lens_manual: false,
            mixer_color: true,
            mixer_adjust: 0,
            mixer_tab: MixerTab::Mixer,
            point_color: Default::default(),
            targeted: None,
            shortcuts: false,
            selected_setting: None,
            slider_keys: Default::default(),
            zoom_key: (false, 1.),
            last_fit: None,
            zoom_anim: None,
            pinch_render: None,
            shown_rect: None,
            viewport_rect: None,
            glide: None,
            last_scheduled_view: Default::default(),
        }
    }
}

pub(in crate::app) use crate::app::presets::data::PresetBrowser;

impl PreviewState {
    /// Whether a render of anything Develop shows runs: the edit's, Before's, the
    /// reference photo's or a magnifier's.
    pub(in crate::app) fn rendering(&self) -> bool {
        [
            &self.task,
            &self.before.task,
            &self.reference.task,
            &self.magnifier.task,
            &self.before_magnifier.task,
        ]
        .into_iter()
        .any(crate::app::task::Task::is_running)
    }
    /// Called before any of those renders starts: with none running, the wait the bar
    /// shows begins anew. The viewport can't tell on its own, as renders can end and
    /// start again between two of its frames, or while it is hidden.
    pub(in crate::app) fn note_start(&mut self) {
        if !self.rendering() {
            self.busy_since = None;
        }
    }
    /// Starts the render of a change, cancelling the running one; with `edit`, an
    /// edit of the same view, lets it finish and show on the way.
    pub(in crate::app) fn start(
        &mut self,
        edit: bool,
        pending: Pending,
    ) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        self.note_start();
        if edit && self.task.is_running() {
            let earlier = std::mem::replace(&mut self.pending, pending);
            self.overtaken.push_back((self.task.id(), earlier));
            self.task.supersede()
        } else {
            self.pending = pending;
            self.overtaken.clear();
            self.sdr_renditions.clear();
            self.task.start()
        }
    }
    /// What render `id` was asked for, if its result is still to show: the latest
    /// render's, or an earlier one an edit let finish and not older than the shown.
    pub(in crate::app) fn request(&self, id: u64) -> Option<Pending> {
        if !self.task.counts(id) || id < self.shown {
            None
        } else if id == self.task.id() {
            Some(self.pending.clone())
        } else {
            self.overtaken
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, p)| p.clone())
        }
    }
    /// Records the SDR rendition mode and AI source submitted with render `id`.
    pub(in crate::app) fn note_sdr_rendition(
        &mut self,
        id: u64,
        mode: crate::model::hdr::SdrRenditionMode,
        ai: Option<crate::develop::AiSource>,
    ) {
        self.sdr_renditions.push((id, mode, ai));
    }
    /// Returns the SDR rendition mode and AI source recorded for render `id`, or
    /// `(HdrOff, None)` if unknown.
    pub(in crate::app) fn sdr_rendition_for(
        &self,
        id: u64,
    ) -> (
        crate::model::hdr::SdrRenditionMode,
        Option<crate::develop::AiSource>,
    ) {
        self.sdr_renditions
            .iter()
            .rev()
            .find(|(i, _, _)| *i == id)
            .map(|(_, mode, ai)| (*mode, ai.clone()))
            .unwrap_or_default()
    }
    /// Forgets render `id`, which the renderer replaced before taking it.
    pub(in crate::app) fn replaced(&mut self, id: u64) {
        self.overtaken.retain(|(i, _)| *i != id);
        self.sdr_renditions.retain(|(i, _, _)| *i != id);
    }
    /// Notes that render `id`'s result is shown: earlier ones no longer are.
    pub(in crate::app) fn showing(&mut self, id: u64) {
        self.shown = id;
        self.overtaken.retain(|(i, _)| *i >= id);
        self.sdr_renditions.retain(|(i, _, _)| *i >= id);
    }
    /// Lets go of the frames of a slider's Alt view, whole and region.
    pub(in crate::app) fn forget_alt_view_frames(&mut self) {
        self.shown_threshold_hdr = None;
        if std::mem::take(&mut self.texture_alt_view) {
            self.texture = None;
            self.texture_clipping = crate::rendered::ClipOverlay::NONE;
        }
        if std::mem::take(&mut self.region_alt_view) {
            self.region = None;
            self.region_clipping = crate::rendered::ClipOverlay::NONE;
        }
    }
    pub(crate) fn clear_document(&mut self) {
        self.task.invalidate();
        self.busy_since = None;
        self.pending = Pending::default();
        self.overtaken.clear();
        self.texture = None;
        self.texture_alt_view = false;
        self.texture_clipping = crate::rendered::ClipOverlay::NONE;
        self.shown_threshold_hdr = None;
        self.region = None;
        self.region_alt_view = false;
        self.region_clipping = crate::rendered::ClipOverlay::NONE;
        self.failed = false;
        self.navigator = None;
        self.histogram = crate::rendered::Histogram::EMPTY;
        self.scope = None;
        self.status.clear();
        self.last_fit_edge = 0;
        self.last_region = None;
        self.mode = TextureMode::Whole;
        self.crop = None;
        self.straighten = None;
        self.region_straighten = None;
        self.opened_orientation = None;
        self.library_thumbnail = None;
        self.deferred_library_thumbnail = false;
        self.thumbnail_requested = None;
        self.sdr_renditions.clear();
        self.peek = Default::default();
        self.before.clear();
        self.magnifier.clear();
        self.before_magnifier.clear();
        self.refining_full = false;
        // The reference's render stays: the reference does.
        // The pixels the readout and loupes read belong to the photo left.
        self.samples = None;
        self.region_samples = None;
        self.samples_recipe = None;
        self.samples_requested = false;
        self.stand_in = None;
        self.embedded = false;
        self.camera_thumbnail_texture = None;
    }
    /// Starts keeping the shown pixels, and whether a render must be asked for
    /// them: not when those kept from an earlier hover still match what is shown,
    /// with no render landed or on its way since.
    pub(in crate::app) fn ask_for_samples(&mut self) -> bool {
        if self.samples_requested {
            return false;
        }
        self.samples_requested = true;
        // A 100% region's render keeps only the region's pixels.
        let kept = match self.mode {
            TextureMode::Whole => self.samples.is_some(),
            TextureMode::Region(_) => self.region_samples.is_some(),
        };
        !kept || self.task.is_running()
    }
    /// Stops keeping the pixels of later renders. Those shown stay until one lands,
    /// so pointing back at an unchanged photo needs no render.
    pub(in crate::app) fn stop_asking_for_samples(&mut self) {
        self.samples_requested = false;
    }
    /// Keeps a landed render's pixels while they are asked for. Otherwise drops
    /// all kept ones, the photo's and its region's, which no longer match it.
    pub(in crate::app) fn keep_samples(&mut self, region: bool, samples: Option<image::RgbImage>) {
        if !self.samples_requested {
            self.samples = None;
            self.region_samples = None;
        } else if region {
            self.region_samples = samples;
        } else {
            self.samples = samples;
        }
    }
    /// The render of `side`, beside the edit.
    pub(in crate::app) fn side(
        &self,
        side: crate::app::develop::before_after::Side,
    ) -> &crate::app::develop::before_after::SidePreview {
        match side {
            crate::app::develop::before_after::Side::Before => &self.before,
            crate::app::develop::before_after::Side::Reference => &self.reference,
        }
    }
    pub(in crate::app) fn side_mut(
        &mut self,
        side: crate::app::develop::before_after::Side,
    ) -> &mut crate::app::develop::before_after::SidePreview {
        match side {
            crate::app::develop::before_after::Side::Before => &mut self.before,
            crate::app::develop::before_after::Side::Reference => &mut self.reference,
        }
    }
    /// Whether a live render of the photo is shown.
    pub(crate) fn live(&self) -> bool {
        self.texture.is_some() && !self.embedded || self.region.is_some()
    }
    /// The stored preview is what shows: there is one, and no live render yet.
    pub(crate) fn standing_in(&self) -> bool {
        self.stand_in.is_some() && !self.live()
    }
}
impl ViewState {
    /// A triangle's click: its clipping warning on or off. A warning turned on turns
    /// Visualize HDR off: Lightroom Classic 15.6 never shows the two together.
    pub(in crate::app) fn toggle_clipping(
        &mut self,
        side: crate::app::develop::clipping::ClipSide,
    ) {
        self.clipping.toggle(side);
        self.visualize_hdr &= !self.clipping.is_on(side);
    }
    /// J, the toolbar's Clipping button and its menu item: both warnings on or off,
    /// Visualize HDR off when they come on ([`Self::toggle_clipping`]).
    pub(in crate::app) fn toggle_clipping_both(&mut self) {
        self.clipping.toggle_both();
        self.visualize_hdr &= !self.clipping.both_on();
    }
    /// Visualize HDR on or off; on turns the clipping warnings off, as in Lightroom.
    pub(in crate::app) fn set_visualize_hdr(&mut self, on: bool) {
        if on && !self.visualize_hdr {
            self.clipping.clear();
        }
        self.visualize_hdr = on;
    }
    /// Moves the view on to where the minimap points, once a frame before the
    /// photo is drawn; see [`Glide`](crate::app::view::navigator::Glide).
    pub(in crate::app) fn glide_pan(&mut self, ctx: &egui::Context, photo: Option<PhotoId>) {
        let Some(glide) = &mut self.glide else {
            return;
        };
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        if glide.step(&mut self.zoom, photo, dt) {
            ctx.request_repaint();
        } else {
            self.glide = None;
        }
    }
    /// Sends the view of `photo` to `at` on the minimap, zoomed in.
    pub(in crate::app) fn glide_to(&mut self, at: [f32; 2], photo: Option<PhotoId>) {
        self.zoom.on = true;
        self.glide = Some(crate::app::view::navigator::Glide::to(
            at,
            self.zoom.pan,
            photo,
        ));
    }
    /// The ICC profile renders convert to for the monitor, captured by each job.
    pub(in crate::app) fn display_profile(&self) -> Option<PathBuf> {
        self.monitor
            .transform(self.system_display.display())
            .map(Into::into)
    }
    /// The tool open.
    pub(in crate::app) fn tool(&self) -> Tool {
        self.tool_slot.tool
    }
    /// Opens `tool`, or none. Any tool counts as taken up
    /// ([`ViewState::tools_taken`]), even one put away again in the same
    /// frame. Leaving Masking, however it is left, ends what it had under
    /// way: the shape waiting to be drawn, a drag and the strokes drawn as
    /// painted ([`MaskTool::left`](crate::app::develop::tools::mask_tool::MaskTool::left)).
    /// Aiming is the selection's, which ends it at the next pass, even when
    /// Masking is open again by then
    /// ([`Editor::end_aiming_off_mask`](crate::app::Editor::end_aiming_off_mask)).
    pub(in crate::app) fn set_tool(&mut self, tool: Tool) {
        if self.tool_slot.tool == Tool::Mask && tool != Tool::Mask {
            self.masking.left();
            self.slider_keys.forget_reveal();
        }
        // A crop drag or turn ends with the tool, even with the button still held: only
        // the Crop tool's frame lets go of it, and one left over would hold the overlay
        // up as if dragged when Crop opens again.
        if tool != Tool::Crop {
            self.crop_drag = None;
            self.crop_turn = None;
            self.crop_clicks = Default::default();
        }
        if tool != Tool::None {
            self.tool_slot.taken += 1;
        }
        self.tool_slot.tool = tool;
        self.film_base_refusal = None;
    }
    /// How many times a tool was taken up: what was begun with no tool open
    /// ends once it moves, though the tool is gone again by the time it is
    /// read.
    pub(in crate::app) fn tools_taken(&self) -> u64 {
        self.tool_slot.taken
    }
    pub(crate) fn is(&self, tool: Tool) -> bool {
        self.tool() == tool
    }
    /// A spot tool is open: Spot Removal or AI Retouch, which share the brush,
    /// the pins and the spot list, each showing only its own spots.
    pub(crate) fn retouching(&self) -> bool {
        matches!(self.tool(), Tool::Remove | Tool::AiRetouch)
    }
    /// An eyedropper is active: White Balance, the Fringe Color Selector, Point
    /// Color's dropper, the film base picker or, in Masking, a mask's own White
    /// Balance selector or Point Color dropper.
    pub(crate) fn picks_color(&self) -> bool {
        matches!(
            self.tool(),
            Tool::WhiteBalance | Tool::Defringe | Tool::PointColor | Tool::FilmBase
        ) || (self.is(Tool::Mask) && self.masking.eyedropper().is_some())
    }
    /// What the eyedropper's loupe asks for.
    pub(crate) fn loupe_prompt(&self) -> &'static str {
        match self.tool() {
            Tool::Defringe => "Pick a purple or green fringe",
            Tool::PointColor => "Pick a color to adjust",
            Tool::FilmBase => "Click the clear film edge",
            Tool::Mask if self.masking.point_color_pick().is_some() => "Pick a color to adjust",
            _ => "Pick a target neutral",
        }
    }
    /// Opens `tool`, or closes it when it is already open.
    pub(crate) fn toggle(&mut self, tool: Tool) {
        self.set_tool(if self.tool() == tool {
            Tool::None
        } else {
            tool
        });
        if matches!(self.tool(), Tool::Crop) {
            let zoomed_out = self
                .last_fit
                .is_some_and(|fit| self.zoom.level <= fit * (1. + 1e-3));
            if !zoomed_out {
                self.zoom.fit();
            }
            self.aspect_read = false;
            self.aspect_carried = false;
        }
        self.ruler = Default::default();
        self.guided.drag = None;
    }
    /// Loads a photo in Develop or the Library's Loupe: as `clear_document`, but
    /// the zoom and its place and the Crop tool stay, as Lightroom's do from photo
    /// to photo, so the next photo is compared as this one was. The photo's aspect
    /// is read again, but as one the tool stayed open onto, which never crops it.
    pub(crate) fn next_document(&mut self) {
        // Zoomed in meanwhile (the Loupe shares the zoom), the Crop tool cannot
        // stay open, as when Develop shows a photo already open. Zoomed out below
        // Fit, Crop stays open (and viewport_ui fits if the next photo is larger).
        let zoomed_out = self
            .last_fit
            .is_some_and(|fit| self.zoom.level <= fit * (1. + 1e-3));
        let crop = self.is(Tool::Crop) && (!self.zoom.on || zoomed_out);
        let (zoom, last_fit) = (self.zoom, self.last_fit);
        self.clear_document();
        (self.zoom, self.last_fit) = (zoom, last_fit);
        if crop {
            self.set_tool(Tool::Crop);
            self.aspect_read = false;
            self.aspect_carried = true;
        }
    }
    /// How far the zoom has eased to its level at `now` (egui's time, in
    /// seconds), from 0 to 1, where it is at rest.
    pub(in crate::app) fn zoom_eased(&self, now: f64) -> f32 {
        self.zoom_anim.map_or(1., |(start, _)| {
            ((now - start) / ZOOM_EASE).clamp(0., 1.) as f32
        })
    }
    pub(crate) fn clear_document(&mut self) {
        self.zoom.fit();
        self.last_fit = None;
        self.zoom_anim = None;
        self.pinch_render = None;
        self.glide = None;
        self.shown_rect = None;
        self.viewport_rect = None;
        self.set_tool(Tool::None);
        self.point_color.selected = None;
        self.targeted = None;
        self.crop_drag = None;
        self.crop_turn = None;
        self.crop_clicks = Default::default();
        self.ruler = Default::default();
        // Ends a histogram drag: the next photo starts from its own values.
        self.tone_drag = None;
        self.levels_open = None;
        self.levels_was_modified = false;
        self.alt_view = None;
        self.retouch.clear_document();
        self.red_eye.clear_document();
        self.masking.clear_document();
        self.slider_keys.forget_reveal();
        self.guided.clear_document();
        // The point marks a place on this photo; the next one has its own.
        self.sample_points.clear_document();
        // The next photo's values come with its first render.
        self.readout.values = None;
        self.readout.at = None;
        self.develop_magnifier.scale = None;
        // Before alone is left with the photo; Before beside the edit stays, as
        // Lightroom keeps its Before/After view from photo to photo.
        if self.compare.before_only() {
            self.compare = Default::default();
        }
    }
}
