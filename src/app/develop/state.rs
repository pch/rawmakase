//! State owned by the document, preview, viewport and preset browser.
use crate::catalog::PhotoId;
use crate::{
    camera_data::{CameraImage, Metadata},
    export_settings::ExportOptions,
    model::recipe::Recipe,
};
use eframe::egui::{self, Vec2};
use std::{path::PathBuf, sync::Arc, time::Instant};

#[derive(Default)]
pub(in crate::app) struct Document {
    /// The photo's load: started when it opens, ended when it closes, and invalidated
    /// alone when the photo stays but what its load would bring no longer counts
    /// (quitting, or the file moving while it loads). Only [`Document::open`],
    /// [`Document::close`] and [`Document::invalidate_load`] change it with the document.
    load: crate::app::task::Task,
    /// The settings, their History and whether they still need saving.
    pub(in crate::app) edit: crate::edit_session::EditSession,
    pub(in crate::app) path: Option<PathBuf>,
    pub(in crate::app) metadata: Option<Metadata>,
    image: Option<Arc<CameraImage>>,
    /// How the decoded photo's colors spread, for Auto black & white, and the
    /// negative conversion they were measured through; measured on first use, and
    /// again for another conversion.
    color_spread: ColorSpreadCell,
    /// A conversion to black & white waiting for the photo to decode, for its
    /// Auto mix.
    pub(in crate::app) pending_treatment: Option<PendingTreatment>,
    /// The photo's own export options, as read with its edit: nothing changes
    /// them while it is open, and a save writes them back with the edit.
    pub(in crate::app) export: ExportOptions,
    pub(in crate::app) catalog_photo: Option<PhotoId>,
    /// Why opening the photo failed: no image is coming.
    pub(in crate::app) failed: Option<String>,
    pub(in crate::app) lightroom_notice: String,
    /// Lightroom's history for the open catalog photo, oldest first.
    pub(in crate::app) lightroom_history: Vec<crate::catalog::HistoryStep>,
    /// What Before shows when not the photo's starting settings: a History step,
    /// snapshot or the edit copied to it. Not saved, as in Lightroom.
    pub(in crate::app) before: Option<Recipe>,
    /// The open catalog photo's Snapshots.
    pub(in crate::app) snapshots: crate::app::develop::panels::snapshots::Snapshots,
    /// The photo's Lightroom settings, as read with its edit, to apply once its
    /// profiles arrive.
    pub(in crate::app) pending_lightroom: Option<String>,
    /// The photo's file as it was when it was opened: what an export of the edit
    /// shown checks it still has. For a photo opened from its editable preview,
    /// the original's identity the catalog recorded for the copy.
    pub(in crate::app) file: Option<crate::storage::Identity>,
    /// What the photo was opened from, once its header arrived: its original, or
    /// its editable preview, until the photo opens again. Only the loader's
    /// header sets it.
    pub(in crate::app) from: crate::app::worker::OpenedFrom,
    /// Where the edit on screen started from.
    pub(in crate::app) origin: EditOrigin,
    /// The raw defaults for this photo, once its profiles are known: what Reset
    /// returns to and Before shows.
    pub(in crate::app) defaults: Option<crate::raw_defaults::Resolved>,
    pub(in crate::app) profiles: Vec<Arc<crate::camera_profiles::CameraProfile>>,
    pub(in crate::app) profile_errors: Vec<String>,
    /// Where the Profile menu lists each of `profiles`.
    pub(in crate::app) profile_groups: crate::camera_profiles::Groups,
    /// The file as it was before the decoded image was made from it (the loader's
    /// reading, not the header's): what AI Denoise's result and an export of it must be
    /// made from. `None` when not known.
    pub(in crate::app) image_file: Option<crate::storage::Identity>,
    /// AI Denoise's result for the decoded image and what the Detail panel says of it.
    pub(in crate::app) ai: crate::app::develop::ai_denoise::Photo,
    /// The Auto estimate for this photo; dropping it with the document cancels it.
    pub(in crate::app) auto: crate::app::task::Task,
    /// Point Color's dropper sampling the photo, off the UI thread.
    pub(in crate::app) point_color_pick: crate::app::task::Task,
    /// The Targeted Adjustment Tool sampling the photo where a drag started.
    pub(in crate::app) targeted_pick: crate::app::task::Task,
    /// What the running estimate measures: the recipe without the settings Auto sets.
    pub(in crate::app) auto_input: Option<Recipe>,
    /// The recipe as Auto last left it; while it is unchanged, Auto has nothing to do.
    pub(in crate::app) auto_applied: Option<Recipe>,
    /// The last Auto tone estimate computed for the current image and its basis
    /// ([`crate::develop::auto_tone_basis`]), so Auto or a Shift-double-click again
    /// with the same basis skips measuring the photo. The estimate still arrives as
    /// [`crate::app::worker::Event::Auto`], applied outside the edit frame.
    pub(in crate::app) auto_tone_cache: Option<(Recipe, crate::develop::AutoTone)>,
    /// Incremented whenever [`Self::set_image`] installs a new image, and captured when
    /// an Auto job starts, so an estimate from an earlier decode (such as half-size) is
    /// not cached against a later one.
    pub(in crate::app) image_generation: u64,
    pub(in crate::app) auto_started_image: Option<u64>,
    /// The recipe [`Editor::auto_in_effect`] last answered for, and its answer, so the
    /// Basic panel does not rebuild what Auto measures on every frame.
    ///
    /// [`Editor::auto_in_effect`]: crate::app::Editor::auto_in_effect
    pub(in crate::app) auto_effect: std::cell::RefCell<Option<(Recipe, bool)>>,
    /// The Transform panel's Upright analysis for this photo.
    pub(in crate::app) upright: crate::app::task::Task,
    /// The Crop panel's Auto straighten analysis for this photo.
    pub(in crate::app) straighten: crate::app::task::Task,
    /// Profile → Fit Camera Look for this photo.
    pub(in crate::app) camera_look: crate::app::task::Task,
    /// The camera thumbnail view's image for this photo, or why there is none, once read.
    pub(in crate::app) camera_thumbnail:
        Option<Result<crate::app::develop::camera_thumbnail::Thumbnail, String>>,
    pub(in crate::app) camera_thumbnail_task: crate::app::task::Task,
}

/// Where a photo's edit in Develop started from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum EditOrigin {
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
pub(in crate::app) enum TextureMode {
    #[default]
    Whole,
    Region([u32; 4]),
}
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
    _lease: Option<crate::develop::gpu::TextureLease>,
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
        id: egui::TextureId,
        size: [usize; 2],
        headroom: f32,
        marks: Option<crate::develop::HdrMarks>,
        lease: crate::develop::gpu::TextureLease,
    ) -> Self {
        Self {
            id,
            size,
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
    _lease: Option<crate::develop::gpu::TextureLease>,
    /// The HDR master's preview of the same view, presented with it on the GPU.
    hdr: Option<PresentedHdr>,
    /// The quarter turns and flips it was rendered with, when known: until a
    /// render for a turned photo lands, it is drawn turned with the photo.
    pub(in crate::app) orientation: Option<Orientation>,
}
impl Picture {
    /// A GPU-presented texture backed by an owned [`crate::develop::gpu::TextureLease`].
    pub(in crate::app) fn presented_lease(
        id: egui::TextureId,
        size: [usize; 2],
        lease: crate::develop::gpu::TextureLease,
        hdr: Option<PresentedHdr>,
    ) -> Self {
        Self {
            id,
            size,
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
    /// Shows `image` in `slot`, reusing its uploaded texture when it has one.
    pub(in crate::app) fn upload(
        slot: &mut Option<Picture>,
        ctx: &egui::Context,
        name: &str,
        image: egui::ColorImage,
    ) {
        let size = image.size;
        match slot.as_mut().and_then(|p| p.handle.clone()) {
            Some(mut handle) => {
                handle.set(image, egui::TextureOptions::LINEAR);
                *slot = Some(handle.into());
            }
            None => {
                *slot = Some(
                    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
                        .into(),
                )
            }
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
/// A recipe's quarter turns and flips, as the photo is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Orientation {
    pub(in crate::app) turns: u8,
    pub(in crate::app) flip_x: bool,
    pub(in crate::app) flip_y: bool,
}
impl Orientation {
    pub(in crate::app) fn of(r: &Recipe) -> Self {
        Self {
            turns: r.rotation,
            flip_x: r.flip_x,
            flip_y: r.flip_y,
        }
    }
    /// The clockwise quarter turns, as the photo is shown, from `self` to `now`;
    /// None when the flips differ too.
    pub(in crate::app) fn turns_to(self, now: Self) -> Option<u8> {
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
pub(in crate::app) struct Pending {
    /// The render is of the photo's full-size image, not of its half-size draft.
    pub(in crate::app) full_size: bool,
    /// What the pixels are rendered with, Visualize Range included, so a picker
    /// never takes a gray preview for the photo.
    pub(in crate::app) recipe: Option<Recipe>,
    pub(in crate::app) mode: TextureMode,
    /// The size of the (cropped) photo whose pixels a region counts, as
    /// [`PreviewState::region_frame`].
    pub(in crate::app) frame: [u32; 2],
    pub(in crate::app) crop: [f32; 4],
    /// The AI Denoise result the render was given.
    pub(in crate::app) ai: RenderedAi,
    /// A slider's Alt view ([`AltView`]): not the photo, so it must not overwrite
    /// the edit's vectorscope or samples.
    pub(in crate::app) alt_view: bool,
    /// Whether the render's histogram is the edit's: all but a Sharpening view's and
    /// an HDR master's threshold view's. A threshold view's of the SDR rendition is the
    /// photo it replaces, judged from the render it shows; an HDR master's comes
    /// unjudged, as the HDR histogram measures the master apart.
    pub(in crate::app) measures: bool,
    /// A slider's threshold view of the HDR master, and how it judged it, which
    /// follows the display's headroom as the master does.
    pub(in crate::app) threshold_hdr:
        Option<(crate::rendered::ClipSide, crate::develop::HdrThreshold)>,
    /// The clipping warnings the render draws into its SDR frame
    /// (`Editor::sdr_clipping`).
    pub(in crate::app) clipping: crate::rendered::ClipOverlay,
}
/// What a slider held with Alt (Option) shows in place of the photo, as in
/// Lightroom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum AltView {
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
pub(in crate::app) enum RenderedAi {
    None,
    Partial,
    Complete,
}
/// The document, photo, region and size a render shows.
pub(in crate::app) struct RenderView {
    pub(in crate::app) image: std::sync::Weak<CameraImage>,
    pub(in crate::app) path: Option<PathBuf>,
    pub(in crate::app) photo: Option<PhotoId>,
    pub(in crate::app) region: Option<[u32; 4]>,
    pub(in crate::app) max_edge: u32,
}
impl RenderView {
    pub(in crate::app) fn same(&self, other: &Self) -> bool {
        self.same_photo(other) && self.region == other.region
    }
    /// The same view panned at 100% or more: only the region it shows moved.
    pub(in crate::app) fn panned(&self, other: &Self) -> bool {
        self.same_photo(other) && self.region.is_some() && other.region.is_some()
    }
    fn same_photo(&self, other: &Self) -> bool {
        self.image.ptr_eq(&other.image)
            && self.path == other.path
            && self.photo == other.photo
            && self.max_edge == other.max_edge
    }
}
pub(in crate::app) struct PreviewState {
    pub(in crate::app) task: crate::app::task::Task,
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
    /// What a held slider label shows in place of the edit.
    pub(in crate::app) peek: crate::app::develop::peek::Peek,
    /// Before's render, while it shows beside the edit.
    pub(in crate::app) before: crate::app::develop::before_after::SidePreview,
    /// The reference photo's render, while its panel shows. Kept from photo to
    /// photo, as the reference stays.
    pub(in crate::app) reference: crate::app::develop::before_after::SidePreview,
    /// The magnifier's render, while it is shown.
    pub(in crate::app) magnifier: crate::app::view::magnifier::MagnifierPreview,
    /// The photo's stored Standard preview, shown while it opens until the
    /// first live render; nothing else reads it.
    pub(in crate::app) stand_in: Option<Picture>,
    /// `texture` is the camera's embedded JPEG, not a render.
    pub(in crate::app) embedded: bool,
}
impl Default for PreviewState {
    fn default() -> Self {
        Self {
            task: Default::default(),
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
            peek: Default::default(),
            before: Default::default(),
            reference: Default::default(),
            magnifier: Default::default(),
            stand_in: None,
            embedded: false,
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
/// The crop, geometry and lens-distortion settings that decide which scan pixels
/// [`crate::develop::auto_negative`] and [`crate::develop::ColorSpread::for_recipe`]
/// sample.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct NegativeFrame {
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
    pub(in crate::app) fn of(r: &Recipe) -> Self {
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
pub(in crate::app) struct NegativeHolder {
    load: u64,
    frame: NegativeFrame,
    conversion: crate::model::negative::NegativeConversion,
}
impl NegativeHolder {
    pub(in crate::app) fn new(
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
    pub(in crate::app) fn holds(&self, load: u64, r: &crate::model::recipe::Recipe) -> bool {
        self.load == load
            && self.frame == NegativeFrame::of(r)
            && r.negative.as_ref() == Some(&self.conversion)
    }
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
    pub(in crate::app) zoom: bool,
    /// The swatch Point Color's Visualize Range shows.
    pub(in crate::app) visualized: Option<usize>,
}

pub(in crate::app) struct ViewState {
    /// Fit or a zoom level, and where; Develop's and the Library's.
    pub(in crate::app) zoom: crate::app::view::navigator::Zoom,
    /// Aperture's Loupe over the fitted photo in Develop.
    pub(in crate::app) magnifier: crate::app::view::magnifier::Magnifier,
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
    /// Before shown while the toolbar's Before button is held: what showed
    /// before the press, and when it was pressed, in egui's seconds.
    pub(in crate::app) before_peek: Option<(crate::app::develop::before_after::Compare, f64)>,
    /// Whether the Before button was drawn this frame, so a peek ends when it
    /// isn't (`Editor::end_before_peek_not_drawn`).
    pub(in crate::app) before_peek_drawn: bool,
    /// The histogram's clipping warnings.
    pub(in crate::app) clipping: crate::app::develop::clipping::ClippingView,
    /// The view of the slider held with Alt, shown in place of the photo only
    /// while it stays held: each frame that draws Develop clears it and the slider
    /// sets it again.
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
    /// A wheel scroll sizing a brush, recorded as one History step when it pauses.
    pub(in crate::app) wheel: crate::app::develop::tools::brush_scroll::WheelGesture,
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
    pub(in crate::app) zoom_anim: Option<(f64, egui::Rect)>,
    pub(in crate::app) shown_rect: Option<egui::Rect>,
    /// Where a minimap click or drag is moving the view.
    pub(in crate::app) glide: Option<crate::app::view::navigator::Glide>,
    /// The view modes and overlay last scheduled for rendering, used by
    /// [`crate::app::Editor::reconcile_view`] to schedule a re-render only when
    /// view-only state changed.
    pub(in crate::app) last_scheduled_view: (RenderModes, crate::app::worker::Overlay),
    /// Whether the window had room for Develop's side tab panel beside the
    /// photo as last laid out.
    pub(in crate::app) develop_tabs_room: bool,
    /// Whether a Develop side tab was explicitly opened while the window had no
    /// room for it beside the photo.
    pub(in crate::app) develop_tabs_peek: bool,
}
impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: Default::default(),
            magnifier: Default::default(),
            minimap: Default::default(),
            viewport: Vec2::ZERO,
            compare: Default::default(),
            histogram_shown: true,
            before_view: crate::app::develop::before_after::Compare::BeforeOnly,
            before_peek: None,
            before_peek_drawn: false,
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
            wheel: Default::default(),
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
            mixer_color: false,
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
            shown_rect: None,
            glide: None,
            last_scheduled_view: Default::default(),
            develop_tabs_room: true,
            develop_tabs_peek: false,
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct PresetBrowser {
    pub(in crate::app) library: Arc<crate::presets::Library>,
    pub(in crate::app) issues: Vec<Option<String>>,
    /// Per preset: the profile it names and the one it renders with instead.
    pub(in crate::app) substitutes: Vec<Option<(String, String)>>,
    pub(in crate::app) filter: String,
    /// The search in the Library's Saved Preset chooser.
    pub(in crate::app) chooser_filter: String,
    pub(in crate::app) favorites: std::collections::BTreeSet<String>,
    /// The groups' order and the hidden presets, from Manage Presets.
    pub(in crate::app) layout: crate::presets::PresetLayout,
    pub(in crate::app) compatible_only: bool,
    pub(in crate::app) favorites_only: bool,
    pub(in crate::app) selected: String,
    pub(in crate::app) preview: Option<Recipe>,
    pub(in crate::app) hover: Option<(usize, Instant)>,
    /// The list as last shown, kept until what it is built from changes.
    pub(in crate::app) list: Option<crate::app::presets::PresetList>,
    /// Counts changes to `favorites`, `layout` and `issues`, which the list depends on.
    pub(in crate::app) revision: u64,
    /// Numbers library scans, so only the latest one is shown.
    pub(in crate::app) scans: u64,
    /// Whether a scan has finished since the app started, so `library` lists
    /// every preset rather than none yet.
    pub(in crate::app) scanned: bool,
    /// The Amount of the preset just applied, while nothing else has changed.
    pub(in crate::app) amount: Option<crate::app::presets::AmountSession>,
    /// Grid or List, as last chosen.
    pub(in crate::app) view: crate::app::presets::PresetView,
}

/// The Looks tab's state (`app::looks`).
#[derive(Default)]
pub(in crate::app) struct LookBrowser {
    pub(in crate::app) filter: String,
    /// Grid or List, as last chosen.
    pub(in crate::app) view: crate::app::presets::PresetView,
    /// The tile under the pointer, by its key, and since when. Its preview is
    /// the Presets tab's: one shows at a time.
    pub(in crate::app) hover: Option<(String, Instant)>,
    /// The profile under the pointer in Basic's open Profile menu (`None`: the
    /// camera matrix), and since when. Kept apart from `hover` because the tab
    /// ends its own hover in every frame the pointer is off its tiles; the
    /// preview is still the Presets tab's.
    pub(in crate::app) menu_hover:
        Option<(Option<Arc<crate::camera_profiles::CameraProfile>>, Instant)>,
    /// Whether Basic's panel was drawn this frame, so the menu could report its
    /// hover. A frame without it (a tool's drawer in its place, the panels
    /// hidden, the Library) ends the menu's preview.
    pub(in crate::app) menu_drawn: bool,
    /// The tile "Browse looks" asked to show, by its section's id and its key:
    /// that section opens, and the tile is scrolled into view once drawn.
    pub(in crate::app) reveal: Option<(crate::app::looks::SectionId, String)>,
    /// The tab's built sections and active tile key, reused while its inputs
    /// stay unchanged.
    pub(in crate::app) cache: Option<crate::app::looks::SectionCache>,
}

impl LookBrowser {
    /// Forgets the closed photo's hover, reveal target and cached sections.
    pub(in crate::app) fn clear_document(&mut self) {
        self.hover = None;
        self.menu_hover = None;
        self.reveal = None;
        self.cache = None;
    }
}

impl PresetBrowser {
    /// Starts counting a new library scan.
    pub(in crate::app) fn next_scan(&mut self) -> u64 {
        self.scans += 1;
        self.scans
    }
    /// Whether `scan` is the latest one started.
    pub(in crate::app) fn is_latest(&self, scan: u64) -> bool {
        scan == self.scans
    }
}

impl Document {
    /// No photo open, with the edit keeping its changes for the editor's one
    /// undo log across Library and Develop.
    pub(in crate::app) fn with_undo_log() -> Self {
        Self {
            edit: crate::edit_session::EditSession::with_undo_log(
                crate::app::shell::undo::sequence,
            ),
            ..Self::default()
        }
    }
    /// Follows the open photo's file to `path`, where a synchronization
    /// found it moved and verified, keeping the edit, its History and
    /// whether it still needs saving; a save that failed on the old path is
    /// tried again on the new one.
    pub(in crate::app) fn relink(&mut self, path: PathBuf) {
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
    pub(in crate::app) fn original<'a>(
        &'a self,
        path: &'a std::path::Path,
    ) -> crate::edits::Original<'a> {
        match self.from.editable_preview() {
            Some(copy) => crate::edits::Original::recorded(path, &copy.original),
            None => crate::edits::Original::file(path),
        }
    }
    /// Whether the photo was opened from its editable preview.
    pub(in crate::app) fn opened_from_copy(&self) -> bool {
        self.from.editable_preview().is_some()
    }
    /// Stands in for opening the file at `path`: its path and its identity as
    /// read now, which saves are checked against.
    #[cfg(test)]
    pub(in crate::app) fn opened_at(&mut self, path: PathBuf) {
        self.file = crate::storage::Identity::read(&path).ok();
        self.path = Some(path);
    }
    /// Opens the document of catalog photo `photo` (or of a file outside the catalog,
    /// with none) and starts its load: what earlier loads bring no longer counts.
    pub(in crate::app) fn open(
        &mut self,
        photo: Option<PhotoId>,
    ) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        self.replace(photo);
        self.load.start()
    }
    /// Closes the document: its load no longer counts, and no photo is open.
    pub(in crate::app) fn close(&mut self) {
        self.load.invalidate();
        self.replace(None);
    }
    /// What the load under way brings no longer counts; the document stays, its edit,
    /// History and save state with it (to save it on quitting, or to open it again where
    /// its file moved).
    pub(in crate::app) fn invalidate_load(&mut self) {
        self.load.invalidate();
    }
    /// The latest load's id, which its results carry.
    pub(in crate::app) fn load_id(&self) -> u64 {
        self.load.id()
    }
    /// Whether the latest load is still under way.
    pub(in crate::app) fn loading(&self) -> bool {
        self.load.is_running()
    }
    /// Whether a result of load `id` still counts.
    #[cfg(test)]
    pub(in crate::app) fn load_counts(&self, id: u64) -> bool {
        self.load.counts(id)
    }
    /// Load `id` is done (its first image arrived, or it failed); a later one's results
    /// still count.
    pub(in crate::app) fn finish_load(&mut self, id: u64) {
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
    #[cfg(test)]
    pub(crate) fn reset(&mut self, catalog_photo: Option<PhotoId>) {
        self.replace(catalog_photo);
    }
    /// For tests: starts a load for the document as it is.
    #[cfg(test)]
    pub(in crate::app) fn start_load(&mut self) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        self.load.start()
    }
}
impl PreviewState {
    /// Starts the render of a change, cancelling the running one; with `edit`, an
    /// edit of the same view, lets it finish and show on the way.
    pub(in crate::app) fn start(
        &mut self,
        edit: bool,
        pending: Pending,
    ) -> (u64, Arc<std::sync::atomic::AtomicBool>) {
        if edit && self.task.is_running() {
            let earlier = std::mem::replace(&mut self.pending, pending);
            self.overtaken.push_back((self.task.id(), earlier));
            self.task.supersede()
        } else {
            self.pending = pending;
            self.overtaken.clear();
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
    /// Forgets render `id`, which the renderer replaced before taking it.
    pub(in crate::app) fn replaced(&mut self, id: u64) {
        self.overtaken.retain(|(i, _)| *i != id);
    }
    /// Notes that render `id`'s result is shown: earlier ones no longer are.
    pub(in crate::app) fn showing(&mut self, id: u64) {
        self.shown = id;
        self.overtaken.retain(|(i, _)| *i >= id);
    }
    /// Lets go of the frames of a slider's Alt view, whole and region.
    pub(in crate::app) fn forget_alt_view_frames(&mut self) {
        self.shown_threshold_hdr = None;
        if std::mem::take(&mut self.texture_alt_view) {
            self.texture = None;
        }
        if std::mem::take(&mut self.region_alt_view) {
            self.region = None;
        }
    }
    pub(crate) fn clear_document(&mut self) {
        self.task.invalidate();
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
        self.peek = Default::default();
        self.before.clear();
        self.magnifier.clear();
        // The reference's render stays: the reference does.
        // The pixels the readout and loupes read belong to the photo left.
        self.samples = None;
        self.region_samples = None;
        self.samples_recipe = None;
        self.samples_requested = false;
        self.stand_in = None;
        self.embedded = false;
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
    /// Color's dropper or the film base picker.
    pub(crate) fn picks_color(&self) -> bool {
        matches!(
            self.tool(),
            Tool::WhiteBalance | Tool::Defringe | Tool::PointColor | Tool::FilmBase
        )
    }
    /// What the eyedropper's loupe asks for.
    pub(crate) fn loupe_prompt(&self) -> &'static str {
        match self.tool() {
            Tool::Defringe => "Pick a purple or green fringe",
            Tool::PointColor => "Pick a color to adjust",
            Tool::FilmBase => "Click the clear film edge",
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
    pub(crate) fn clear_document(&mut self) {
        self.zoom.fit();
        self.last_fit = None;
        self.zoom_anim = None;
        self.glide = None;
        self.shown_rect = None;
        self.set_tool(Tool::None);
        self.point_color.selected = None;
        self.targeted = None;
        self.crop_drag = None;
        self.crop_turn = None;
        self.crop_clicks = Default::default();
        self.ruler = Default::default();
        // Ends a histogram drag: the next photo starts from its own values.
        self.tone_drag = None;
        self.alt_view = None;
        self.retouch.clear_document();
        self.red_eye.clear_document();
        self.masking.clear_document();
        self.guided.clear_document();
        // The point marks a place on this photo; the next one has its own.
        self.sample_points.clear_document();
        // The next photo's values come with its first render.
        self.readout.values = None;
        self.readout.at = None;
        // Before alone is left with the photo; Before beside the edit stays, as
        // Lightroom keeps its Before/After view from photo to photo.
        if self.compare.before_only() {
            self.compare = Default::default();
        }
    }
}
impl PresetBrowser {
    pub(crate) fn clear_document(&mut self) {
        self.revision += 1;
        self.issues.clear();
        self.substitutes.clear();
        self.selected.clear();
        self.preview = None;
        self.hover = None;
        self.amount = None;
    }
}

impl Document {
    pub(crate) fn full(&self) -> Option<&Arc<CameraImage>> {
        self.image.as_ref()
    }
    /// The image analyses that need the photo at its largest run on: the
    /// full-size image, or the editable preview a photo opened from (reduced,
    /// and final, with nothing larger after it). `None` while only an
    /// original's half-size draft is here.
    pub(crate) fn largest(&self) -> Option<&Arc<CameraImage>> {
        self.full().filter(|im| !im.fast || self.opened_from_copy())
    }
    /// What applying XMP or Lightroom settings measures for Auto, on the full-size
    /// image when it is decoded.
    pub(crate) fn measures(&self) -> Option<crate::develop::Measures<'_>> {
        self.full()
            .map(|image| crate::develop::Measures(image.as_ref()))
    }
    pub(crate) fn set_image(&mut self, full: Arc<CameraImage>) {
        self.image = Some(full);
        self.image_generation += 1;
        self.auto_tone_cache = None;
        self.color_spread = Default::default();
        // A result belongs to the image it was made for, as does the file it came from.
        self.ai = Default::default();
        self.image_file = None;
    }
    /// The AI Denoise source a render of `image` with `setting` uses: the latest result,
    /// partial or final, when the setting renders AI Denoise and `image` is this
    /// document's own (never another photo's, such as Reference View's).
    pub(crate) fn ai_source(
        &self,
        image: &Arc<CameraImage>,
        setting: &crate::model::ai_denoise::AiDenoise,
    ) -> Option<crate::develop::AiSource> {
        let own = self.image.as_ref().is_some_and(|i| Arc::ptr_eq(i, image));
        (own && setting.renders())
            .then(|| self.ai.source().cloned())
            .flatten()
    }
    /// How the decoded photo's colors spread, through its edit's conversion and crop,
    /// once it is decoded.
    pub(in crate::app) fn color_spread(&self) -> Option<crate::develop::ColorSpread> {
        self.colors().spread(self.edit.recipe())
    }
    /// The recipe to edit, and what the photo's colors are measured from, borrowed
    /// apart so a panel can measure them only when it needs them.
    pub(in crate::app) fn recipe_and_colors(&mut self) -> (&mut Recipe, PhotoColorSource<'_>) {
        (
            self.edit.recipe_mut(),
            PhotoColorSource {
                image: self.image.as_ref(),
                spread: &self.color_spread,
                metadata: self.metadata.as_ref(),
            },
        )
    }
    fn colors(&self) -> PhotoColorSource<'_> {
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
pub(in crate::app) struct PendingTreatment {
    pub(in crate::app) treatment: crate::model::recipe::Treatment,
    pub(in crate::app) recipe: Recipe,
}

/// The decoded photo and its measured colors, for Auto black & white.
#[derive(Clone, Copy)]
pub(in crate::app) struct PhotoColorSource<'a> {
    image: Option<&'a Arc<CameraImage>>,
    spread: &'a ColorSpreadCell,
    pub(in crate::app) metadata: Option<&'a Metadata>,
}
impl PhotoColorSource<'_> {
    /// How the photo's colors spread for `r`, measured on first use once it is decoded,
    /// and again when a negative conversion or its crop/geometry changes.
    pub(in crate::app) fn spread(&self, r: &Recipe) -> Option<crate::develop::ColorSpread> {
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
