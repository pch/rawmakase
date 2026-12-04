//! Develop's HDR preview (docs/hdr.md#display): the HDR master of an edit with HDR
//! on, shown above SDR white on a display with headroom, in place of its SDR
//! rendition, in every view of the photo Develop draws: Fit, zoomed out, a 100%
//! region, and each side of Before/After and Reference View.
//!
//! Each place the master can show is a [`Slot`]. A whole photo renders on the CPU
//! from a reduced copy of it (twice the size shown, as `develop::preview` makes it),
//! a 100% region from the full photo. One worker renders them, the latest request of
//! each slot only, the edit's region first; asking a slot for something else cancels
//! its render under way. Pixels go to a 16-bit float texture in extended sRGB, the
//! window surface's encoding (`platform::display::Layer`), held to the display's
//! headroom by the HDR limit's roll-off. A result is shown only while it still
//! matches the photo, the edit, the part of it and the headroom it was rendered for;
//! a display change is a view change, never an edit.
//!
//! Visualize HDR and the clipping warning (J) of an HDR edit, as Lightroom's, have
//! slots of their own: the same master, rendered whatever the display, drawn as the
//! color of each pixel's light above SDR white and of its crushed shadows, and left
//! clear elsewhere ([`marks`]).
use crate::app::worker::Latest;
use crate::camera_data::CameraImage;
use crate::develop::AiSource;
use crate::model::recipe::Recipe;
use eframe::{egui, egui_wgpu};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Where a preview shows. Its index is its worker lane: lower lanes render first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Slot {
    /// The edit's 100% region, drawn over its whole photo.
    Region,
    /// The edit's whole photo, in Fit or zoomed out.
    Whole,
    /// Before's 100% region.
    BeforeRegion,
    /// Before's whole photo.
    BeforeWhole,
    /// The reference photo's 100% region.
    ReferenceRegion,
    /// The reference photo's whole photo.
    ReferenceWhole,
    /// The overlay ([`Marks`]) of the shown photo's 100% region.
    OverlayRegion,
    /// The overlay ([`Marks`]) of the shown photo's whole photo.
    OverlayWhole,
}
const SLOTS: usize = 8;
impl Slot {
    const ALL: [Slot; SLOTS] = [
        Slot::Region,
        Slot::Whole,
        Slot::BeforeRegion,
        Slot::BeforeWhole,
        Slot::ReferenceRegion,
        Slot::ReferenceWhole,
        Slot::OverlayRegion,
        Slot::OverlayWhole,
    ];
    fn lane(self) -> usize {
        self as usize
    }
    /// Whether this slot holds an overlay ([`Marks`]) rather than the master.
    fn overlay(self) -> bool {
        matches!(self, Slot::OverlayRegion | Slot::OverlayWhole)
    }
}

/// Which part of a photo a preview renders, in the pixels of the photo as its
/// geometry lays it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Part {
    /// The whole photo within this long edge.
    Whole(u32),
    /// This region `[x, y, w, h]` at 100%.
    Region([u32; 4]),
}

/// What an overlay slot draws over the photo of its master ([`marks`]): Visualize
/// HDR's stops, the clipping warning's (J) light above white and crushed shadows, or
/// both. A master's own slots draw none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct Marks {
    pub(in crate::app) visualize: bool,
    pub(in crate::app) clipping: crate::rendered::ClipOverlay,
}

/// What a preview was rendered for.
#[derive(Clone, Debug)]
pub(in crate::app) struct Key {
    /// The decoded photo, by its allocation: a reopened or replaced photo is another.
    /// Held weakly, so the allocation, and with it this identity, can't be reused by
    /// another photo while the key exists.
    image: std::sync::Weak<CameraImage>,
    recipe: Recipe,
    /// The AI Denoise source the render blends in, as the SDR rendition's render job
    /// captures it: each result, partial or final, is a new render.
    ai: Option<AiSource>,
    part: Part,
    /// The display's headroom, to a tenth of a stop: macOS moves it with the
    /// display's brightness, and each step is a new render.
    headroom: i32,
    /// What an overlay slot draws of the master.
    marks: Marks,
}
impl Key {
    pub(in crate::app) fn new(
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        ai: Option<&AiSource>,
        part: Part,
        headroom: f32,
    ) -> Self {
        Self {
            image: Arc::downgrade(image),
            recipe: recipe.clone(),
            ai: ai.cloned(),
            part,
            headroom: (headroom.log2() * 10.).round() as i32,
            marks: Marks::default(),
        }
    }
    /// This key for an overlay slot drawing `marks`.
    pub(in crate::app) fn with_marks(self, marks: Marks) -> Self {
        Self { marks, ..self }
    }
    #[cfg(test)]
    pub(in crate::app) fn marks(&self) -> Marks {
        self.marks
    }
    /// The display headroom this preview is for, to a tenth of a stop.
    pub(in crate::app) fn headroom(&self) -> f32 {
        (self.headroom as f32 / 10.).exp2()
    }
    pub(in crate::app) fn part(&self) -> Part {
        self.part
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Weak::ptr_eq(&self.image, &other.image)
            && self.recipe == other.recipe
            && self.ai == other.ai
            && self.part == other.part
            && self.headroom == other.headroom
            && self.marks == other.marks
    }
}

struct Job {
    slot: Slot,
    key: Key,
    /// Which request of its slot this is: a key asked for again is a new attempt,
    /// and only the latest attempt's result counts.
    attempt: u64,
    image: Arc<CameraImage>,
    /// Set when its slot asks for something else, or the worker stops.
    cancel: Arc<AtomicBool>,
}

/// What Develop shows of an HDR edit, for the Basic panel's note.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Presentation {
    /// The master, up to this many stops above SDR white.
    Hdr { stops: f32 },
    /// The SDR rendition, while the master for the edit as it is now renders.
    Rendering,
    /// The SDR rendition: the master for the edit as it is now failed to render.
    Failed(String),
    /// The SDR rendition, for this reason.
    Sdr(&'static str),
    /// A slider's threshold view of the master's `side`, in place of the photo: its
    /// light above white by the display's headroom, or by its stop with Visualize
    /// HDR, or its crushed channels.
    Threshold {
        side: crate::rendered::ClipSide,
        visualize: bool,
    },
}

/// What the worker hands back for an attempt: the render, or why it failed.
type Outcome = (u64, Result<Done, String>);

/// A finished render: RGBA half floats, row by row, and the master they show.
struct Done {
    key: Key,
    width: u32,
    height: u32,
    rgba: Vec<u16>,
    master: Master,
}

/// A shown preview's master, for the RGB readout: linear ProPhoto (1 = graphics
/// white) as half floats, row by row, at the preview's size. Halves keep a fifth of a
/// percent, a few thousandths of a stop, at half an `f32`'s memory.
#[derive(Default)]
struct Master(Vec<[u16; 3]>);

/// A preview on the screen: its key, texture and master.
struct Shown {
    key: Key,
    id: egui::TextureId,
    /// Kept alive while egui draws it.
    _texture: wgpu::Texture,
    width: u32,
    height: u32,
    master: Master,
}

/// One slot's requests and what it shows.
#[derive(Default)]
struct State {
    /// The latest request, its attempt, and the flag that cancels its render.
    requested: Option<Key>,
    attempt: u64,
    cancel: Option<Arc<AtomicBool>>,
    shown: Option<Shown>,
    /// Why the render for this key failed.
    failure: Option<(Key, String)>,
}

pub(in crate::app) struct HdrPreview {
    worker: Latest<Job>,
    done: Arc<Mutex<[Option<Outcome>; SLOTS]>>,
    slots: [State; SLOTS],
    /// The slots the frame drawn so far asked for or kept ([`Self::sweep`]).
    used: [bool; SLOTS],
}

impl HdrPreview {
    pub(in crate::app) fn new(ctx: egui::Context) -> Self {
        let done: Arc<Mutex<[Option<Outcome>; SLOTS]>> = Arc::default();
        let out = done.clone();
        let worker = Latest::with_lanes(SLOTS, move |job: Job| {
            // A panic is this key's failure too, so its note shows and the next edit
            // asks again.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(&job)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the renderer stopped unexpectedly")))
                .map_err(|e| format!("{e:#}"));
            out.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[job.slot.lane()] =
                Some((job.attempt, result));
            ctx.request_repaint();
        });
        Self {
            worker,
            done,
            slots: Default::default(),
            used: [false; SLOTS],
        }
    }
    /// Stops the worker; a render under way is cancelled and dropped.
    pub(in crate::app) fn stop(&mut self) -> crate::app::task::Stopping {
        for state in &self.slots {
            if let Some(cancel) = &state.cancel {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        self.worker.stop()
    }
    /// Asks `slot` for the preview `key` describes, unless it was asked for already.
    /// A render of its earlier request is cancelled.
    pub(in crate::app) fn request(&mut self, slot: Slot, key: Key, image: Arc<CameraImage>) {
        self.used[slot.lane()] = true;
        let state = &mut self.slots[slot.lane()];
        if state.requested.as_ref() == Some(&key) {
            return;
        }
        if let Some(old) = state.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        state.requested = Some(key.clone());
        state.attempt += 1;
        state.cancel = Some(cancel.clone());
        // A key asked for again renders again, and its earlier failure goes.
        state.failure = None;
        self.worker.submit_to(
            slot.lane(),
            Job {
                slot,
                key,
                attempt: state.attempt,
                image,
                cancel,
            },
        );
    }
    /// Forgets what `slot` was asked for and shows, freeing its texture: for a view
    /// that is gone, e.g. a 100% region after zooming out.
    pub(in crate::app) fn release(&mut self, slot: Slot, state: Option<&egui_wgpu::RenderState>) {
        let lane = slot.lane();
        let slot_state = std::mem::take(&mut self.slots[lane]);
        if let Some(cancel) = &slot_state.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        // Attempts keep counting, so a result still on its way is never taken for
        // a later request's.
        self.slots[lane].attempt = slot_state.attempt;
        if let (Some(shown), Some(state)) = (slot_state.shown, state) {
            state.renderer.write().free_texture(&shown.id);
        }
    }
    /// Whether `slot` was asked for or shows anything.
    fn holds(&self, slot: Slot) -> bool {
        let state = &self.slots[slot.lane()];
        state.requested.is_some() || state.shown.is_some()
    }
    /// Keeps what `slot` holds through this frame's [`Self::sweep`] without asking
    /// it for anything: the whole photo under a region still rendering.
    pub(in crate::app) fn keep(&mut self, slot: Slot) {
        self.used[slot.lane()] = true;
    }
    /// Ends a frame: releases each slot the frame neither asked for nor kept, as
    /// its view is gone, however it went (zoomed out, a comparison closed, a
    /// reference photo removed, another module). The edit's whole photo stays, to
    /// show again when Fit returns to the same edit.
    pub(in crate::app) fn sweep(&mut self, state: Option<&egui_wgpu::RenderState>) {
        for slot in Slot::ALL {
            if !self.used[slot.lane()] && slot != Slot::Whole && self.holds(slot) {
                self.release(slot, state);
            }
        }
        self.used = [false; SLOTS];
    }
    /// The texture `slot` has for `key`, uploading a finished render first; `None`
    /// until the render for exactly `key` is there.
    pub(in crate::app) fn texture(
        &mut self,
        slot: Slot,
        key: &Key,
        state: &egui_wgpu::RenderState,
    ) -> Option<egui::TextureId> {
        if let Some(done) = self.collect(slot) {
            self.upload(slot, done, state);
        }
        let shown = self.slots[slot.lane()].shown.as_ref()?;
        (&shown.key == key).then_some(shown.id)
    }
    /// Takes the worker's result for `slot`: a finished render of its latest
    /// request, to be uploaded, or that request's failure, kept for its note. A
    /// result of an older attempt is dropped, even one for the same key: a newer one
    /// is on its way.
    fn collect(&mut self, slot: Slot) -> Option<Done> {
        let (attempt, result) = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[slot.lane()]
        .take()?;
        let state = &mut self.slots[slot.lane()];
        if attempt != state.attempt {
            return None;
        }
        match result {
            Ok(done) => {
                state.failure = None;
                Some(done)
            }
            Err(e) => {
                state.failure = state.requested.clone().map(|key| (key, e));
                None
            }
        }
    }
    /// Whether `slot` draws the preview for `key`.
    pub(in crate::app) fn shows(&self, slot: Slot, key: &Key) -> bool {
        self.slots[slot.lane()]
            .shown
            .as_ref()
            .is_some_and(|shown| &shown.key == key)
    }
    /// The master's value (linear ProPhoto, 1 = graphics white) under `pos` of the
    /// preview `slot` draws for `key` at `at`; `None` off it, or while it doesn't
    /// draw that preview.
    pub(in crate::app) fn master_at(
        &self,
        slot: Slot,
        key: &Key,
        at: egui::Rect,
        pos: egui::Pos2,
    ) -> Option<[f32; 3]> {
        let shown = self.slots[slot.lane()]
            .shown
            .as_ref()
            .filter(|s| &s.key == key)?;
        let (x, y) = crate::app::develop::readout::index_at(shown.width, shown.height, at, pos)?;
        let p = shown.master.0.get((y * shown.width + x) as usize)?;
        Some(p.map(unhalf))
    }
    /// Why the render for `key` in `slot` failed, if it did.
    pub(in crate::app) fn failure(&self, slot: Slot, key: &Key) -> Option<&str> {
        self.slots[slot.lane()]
            .failure
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, e)| e.as_str())
    }
    fn upload(&mut self, slot: Slot, done: Done, state: &egui_wgpu::RenderState) {
        let size = wgpu::Extent3d {
            width: done.width,
            height: done.height,
            depth_or_array_layers: 1,
        };
        let texture = state.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("HDR preview"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes: Vec<u8> = done.rgba.iter().flat_map(|v| v.to_ne_bytes()).collect();
        state.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(done.width * 8),
                rows_per_image: Some(done.height),
            },
            size,
        );
        let view = texture.create_view(&Default::default());
        let mut renderer = state.renderer.write();
        let id = renderer.register_native_texture(&state.device, &view, wgpu::FilterMode::Linear);
        let shown = Shown {
            key: done.key,
            id,
            _texture: texture,
            width: done.width,
            height: done.height,
            master: done.master,
        };
        if let Some(old) = self.slots[slot.lane()].shown.replace(shown) {
            renderer.free_texture(&old.id);
        }
    }
}

/// The HDR master of the part of `job`'s photo its key names, encoded for the window.
fn render(job: &Job) -> anyhow::Result<Done> {
    let key = &job.key;
    let recipe = key.recipe.checked()?;
    let cancel = rawmakase_cancel::Cancel::new(&job.cancel);
    let ai = key.ai.as_ref();
    // An overlay's master marks the pixels outside the photo, as a threshold view's
    // does, so they are judged as no light; nothing reads its master back.
    if job.slot.overlay() {
        let part = match key.part {
            Part::Whole(edge) => Err(edge),
            Part::Region(region) => Ok(region),
        };
        let master = crate::develop::threshold_master(&job.image, &recipe, ai, part, cancel)?;
        return Ok(Done {
            key: key.clone(),
            width: master.width,
            height: master.height,
            rgba: marks(
                &master.pixels,
                key.marks,
                key.headroom(),
                key.recipe.hdr.peak(),
            ),
            master: Master::default(),
        });
    }
    let master = match key.part {
        Part::Whole(edge) => {
            crate::develop::render_hdr_preview(&job.image, &recipe, ai, edge, cancel)?
        }
        Part::Region(region) => {
            crate::develop::render_hdr_region(&job.image, &recipe, ai, region, cancel)?
        }
    };
    Ok(Done {
        key: key.clone(),
        width: master.width,
        height: master.height,
        rgba: encode(&master.pixels, key.headroom()),
        master: Master(master.pixels.iter().map(|p| p.map(half)).collect()),
    })
}

/// The overlay `marks` draws over HDR master pixels (linear ProPhoto, 1 = graphics
/// white, after the limit's `peak`), RGBA half floats, premultiplied as egui draws
/// them, as Lightroom draws Visualize HDR and the clipping warning (J) while its SDR
/// preview is off. A pixel whose brightest channel is above white takes the threshold
/// view's color ([`crate::rendered::hdr_highlight`]): its stop's with Visualize HDR,
/// otherwise the warning's for a display with `headroom`. A pixel whose channels are
/// all crushed takes the shadows' warning color, as in SDR, judged in Melissa RGB.
/// Each is opaque; the rest are clear, so the photo shows through, and so are pixels
/// outside the photo, which the master marks NaN.
pub(in crate::app) fn marks(
    pixels: &[[f32; 3]],
    marks: Marks,
    headroom: f32,
    peak: f32,
) -> Vec<u16> {
    use crate::rendered::{ClipOverlay, ClipSide, hdr_highlight};
    let light = marks.visualize || marks.clipping.highlights;
    let crushed = |p: &[f32; 3]| {
        p.iter()
            .all(|v| !v.is_nan() && ClipSide::Shadows.clips(crate::color::srgb_encode(v.max(0.))))
    };
    pixels
        .iter()
        .flat_map(|p| {
            let shown = light
                .then(|| hdr_highlight(*p, headroom, peak, marks.visualize))
                .flatten()
                .or((marks.clipping.shadows && crushed(p)).then_some(ClipOverlay::SHADOW_COLOR));
            match shown {
                Some(rgb) => {
                    let [r, g, b] = rgb.map(|c| half(f32::from(c) / 255.));
                    [r, g, b, half(1.)]
                }
                None => [0; 4],
            }
        })
        .collect()
}

/// HDR master pixels (linear ProPhoto, 1 = graphics white) as extended sRGB half
/// floats for the window ([`crate::color::hdr_output::extended_srgb`]), RGBA.
pub(in crate::app) fn encode(pixels: &[[f32; 3]], headroom: f32) -> Vec<u16> {
    pixels
        .iter()
        .flat_map(|p| {
            let [r, g, b] = crate::color::hdr_output::extended_srgb(*p, headroom).map(half);
            [r, g, b, half(1.)]
        })
        .collect()
}

/// `v` as IEEE 754 half-precision bits, rounded to nearest; finite inputs only.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    if exponent <= 0 {
        // Subnormal or zero: below 2^-14, far darker than anything shown.
        return sign;
    }
    if exponent >= 31 {
        return sign | 0x7bff;
    }
    // Added, not or-ed: a mantissa that rounds up carries into the exponent.
    let rounded = ((exponent as u32) << 10) + ((mantissa + 0x1000) >> 13);
    sign | rounded.min(0x7bff) as u16
}

/// Half-precision bits as the value they hold.
fn unhalf(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1. } else { 1. };
    let exponent = ((h >> 10) & 0x1f) as i32;
    let mantissa = (h & 0x3ff) as f32;
    if exponent == 0 {
        return sign * mantissa * 2f32.powi(-24);
    }
    sign * (1. + mantissa / 1024.) * 2f32.powi(exponent - 15)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Graphics white is extended sRGB 1, light above it encodes above 1 up to the
    /// display's headroom, and a neutral stays neutral.
    #[test]
    fn the_preview_encodes_extended_srgb_within_the_headroom() {
        let pixels = [[1.; 3], [4.; 3], [100.; 3], [0.18; 3]];
        let out = encode(&pixels, 4.);
        let px = |i: usize| {
            [
                unhalf(out[i * 4]),
                unhalf(out[i * 4 + 1]),
                unhalf(out[i * 4 + 2]),
            ]
        };
        assert!(px(0).iter().all(|v| (v - 1.).abs() < 2e-3), "{:?}", px(0));
        let top = crate::color::srgb_encode(4.);
        assert!(px(2).iter().all(|v| *v <= top + 1e-2), "{:?}", px(2));
        assert!(px(1).iter().all(|v| *v > 1.5), "{:?}", px(1));
        let gray = px(3);
        assert!((gray[0] - gray[1]).abs() < 2e-3 && (gray[1] - gray[2]).abs() < 2e-3);
        assert_eq!(unhalf(out[3]), 1.);
    }

    /// A headroom that moves within a tenth of a stop keeps the shown preview; one
    /// that moves further asks for a new render.
    #[test]
    fn the_key_follows_the_headroom_in_tenths_of_a_stop() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let recipe = Recipe::default();
        let key = |headroom| Key::new(&image, &recipe, None, Part::Whole(100), headroom);
        assert_eq!(key(4.), key(4.05));
        assert_ne!(key(4.), key(4.4));
        assert!((key(4.).headroom() - 4.).abs() < 1e-3);
        assert_ne!(
            key(4.),
            Key::new(&image, &recipe, None, Part::Region([0, 0, 100, 100]), 4.)
        );
        let (_, other) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        assert_ne!(
            key(4.),
            Key::new(&other, &recipe, None, Part::Whole(100), 4.)
        );
        assert_ne!(key(4.), key(4.).with_marks(VISUALIZE), "an overlay's marks");
        // A closed photo's key keeps its identity: no photo opened later is it.
        let closed = Key::new(&other, &recipe, None, Part::Whole(100), 4.);
        drop(other);
        for _ in 0..8 {
            let (_, next) =
                crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
            assert_ne!(closed, Key::new(&next, &recipe, None, Part::Whole(100), 4.));
        }
    }

    const VISUALIZE: Marks = Marks {
        visualize: true,
        clipping: crate::rendered::ClipOverlay::NONE,
    };
    /// Visualize HDR's overlay alone.
    fn overlay(pixels: &[[f32; 3]]) -> Vec<u16> {
        marks(pixels, VISUALIZE, 1., 1.)
    }

    fn hdr_recipe() -> Recipe {
        let mut recipe = Recipe::default();
        recipe.hdr.enabled = true;
        recipe
    }

    /// Takes `slot`'s result from the worker, waiting at most ten seconds.
    fn finished(preview: &HdrPreview, slot: Slot) -> (u64, Result<Done, String>) {
        let start = std::time::Instant::now();
        loop {
            if let Some(done) = preview.done.lock().unwrap()[slot.lane()].take() {
                return done;
            }
            assert!(start.elapsed().as_secs() < 10, "no HDR preview");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A request renders the master of exactly the photo, edit, size and headroom it
    /// names, within the fit size; asking again for the same key renders nothing new.
    #[test]
    fn a_request_renders_the_master_it_names_once() {
        let ctx = egui::Context::default();
        let (_, image) = crate::app::testing::editor_with_blue_photo(
            &ctx,
            crate::app::preferences::session::Session::default(),
            false,
        );
        let mut preview = HdrPreview::new(ctx);
        let key = Key::new(&image, &hdr_recipe(), None, Part::Whole(16), 4.);
        preview.request(Slot::Whole, key.clone(), image.clone());
        let done = finished(&preview, Slot::Whole).1.expect("an HDR master");
        assert_eq!(done.key, key);
        assert!(done.width.max(done.height) <= 16 && done.width > 0);
        assert_eq!(done.rgba.len(), (done.width * done.height * 4) as usize);
        preview.request(Slot::Whole, key, image);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(preview.done.lock().unwrap()[Slot::Whole.lane()].is_none());
        let _ = preview.stop();
    }

    /// An overlay slot renders the same master as Visualize HDR's overlay; the
    /// master's slot keeps its own encoding.
    #[test]
    fn an_overlay_slot_renders_the_overlay_of_the_master() {
        let ctx = egui::Context::default();
        let (_, image) = crate::app::testing::editor_with_blue_photo(
            &ctx,
            crate::app::preferences::session::Session::default(),
            false,
        );
        let mut recipe = hdr_recipe();
        recipe.exposure = 3.;
        let mut preview = HdrPreview::new(ctx);
        let key = Key::new(&image, &recipe, None, Part::Whole(16), 1.);
        preview.request(
            Slot::OverlayWhole,
            key.clone().with_marks(VISUALIZE),
            image.clone(),
        );
        preview.request(Slot::Whole, key, image.clone());
        let shown = finished(&preview, Slot::OverlayWhole)
            .1
            .expect("an overlay");
        let master = finished(&preview, Slot::Whole).1.expect("a master");
        let pixels: Vec<[f32; 3]> = (master.master.0.iter()).map(|p| p.map(unhalf)).collect();
        assert_eq!(shown.rgba, overlay(&pixels));
        assert!(
            shown.rgba.chunks(4).any(|p| p[3] != 0),
            "light above white is colored"
        );
        // The clipping warning's marks, for the display's headroom its key names.
        let warned = Marks {
            visualize: false,
            clipping: crate::rendered::ClipOverlay {
                highlights: true,
                shadows: true,
            },
        };
        let key = Key::new(&image, &recipe, None, Part::Whole(16), 2.).with_marks(warned);
        preview.request(Slot::OverlayWhole, key, image);
        let shown = finished(&preview, Slot::OverlayWhole).1.expect("J's marks");
        assert_eq!(shown.rgba, marks(&pixels, warned, 2., recipe.hdr.peak()));
        let _ = preview.stop();
    }

    /// An overlay leaves the corners outside the photo clear, as the threshold view
    /// shows them unclipped, though grain takes their white above graphics white:
    /// the master it judges marks them, on the grid it rendered, at Fit and at 100%.
    #[test]
    fn an_overlay_leaves_the_corners_outside_the_photo_clear() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut recipe = hdr_recipe();
        recipe.transform.rotate = 10.;
        recipe.transform.scale = 0.8;
        recipe.effects.grain = 0.8;
        let all = Marks {
            visualize: false,
            clipping: crate::rendered::ClipOverlay {
                highlights: true,
                shadows: true,
            },
        };
        let mut preview = HdrPreview::new(ctx);
        let parts = [
            (Slot::OverlayWhole, Part::Whole(16)),
            (Slot::OverlayRegion, Part::Region([0, 0, 6, 4])),
        ];
        for (slot, part) in parts {
            for marks in [all, VISUALIZE] {
                let key = Key::new(&image, &recipe, None, part, 1.).with_marks(marks);
                preview.request(slot, key, image.clone());
                let shown = finished(&preview, slot).1.expect("an overlay");
                assert_eq!(shown.rgba[..4], [0; 4], "{part:?}, {marks:?}");
            }
        }
        let _ = preview.stop();
    }

    /// A region renders at 100%: the part of the full photo it names, at its size.
    #[test]
    fn a_region_renders_at_full_size() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        let key = Key::new(&image, &hdr_recipe(), None, Part::Region([4, 2, 10, 6]), 4.);
        preview.request(Slot::Region, key.clone(), image);
        let done = finished(&preview, Slot::Region).1.expect("an HDR region");
        assert_eq!((done.key, done.width, done.height), (key, 10, 6));
        let _ = preview.stop();
    }

    /// Asking a slot for something else cancels its render under way, whose result
    /// is then never kept; another slot's render goes on.
    #[test]
    fn a_new_request_cancels_the_slots_render_alone() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        // The worker is stopped, so the jobs stay queued and their flags can be read.
        let _ = preview.worker.stop();
        let key = |edge| Key::new(&image, &hdr_recipe(), None, Part::Whole(edge), 4.);
        preview.request(Slot::Whole, key(16), image.clone());
        preview.request(Slot::BeforeWhole, key(16), image.clone());
        let first = preview.slots[Slot::Whole.lane()].cancel.clone().unwrap();
        let other = preview.slots[Slot::BeforeWhole.lane()]
            .cancel
            .clone()
            .unwrap();
        preview.request(Slot::Whole, key(24), image.clone());
        assert!(first.load(Ordering::Relaxed));
        assert!(!other.load(Ordering::Relaxed));
        // The first attempt's late result is not the second's.
        preview.done.lock().unwrap()[Slot::Whole.lane()] = Some((1, Err("cancelled".into())));
        assert!(preview.collect(Slot::Whole).is_none());
        assert_eq!(preview.failure(Slot::Whole, &key(24)), None);
        assert_eq!(preview.failure(Slot::Whole, &key(16)), None);
        // A cancelled render stops early with an error.
        let job = Job {
            slot: Slot::Whole,
            key: key(16),
            attempt: 1,
            image: image.clone(),
            cancel: first,
        };
        assert!(render(&job).is_err());
        // Stopping cancels every slot's render.
        let _ = preview.stop();
        assert!(other.load(Ordering::Relaxed));
    }

    /// A released slot forgets its request, so asking again renders again, and a
    /// result of its earlier request that lands later is dropped.
    #[test]
    fn a_released_slot_drops_its_late_result() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        let _ = preview.worker.stop();
        let key = Key::new(&image, &hdr_recipe(), None, Part::Region([0, 0, 8, 8]), 4.);
        preview.request(Slot::Region, key.clone(), image.clone());
        let cancel = preview.slots[Slot::Region.lane()].cancel.clone().unwrap();
        assert!(preview.holds(Slot::Region));
        preview.release(Slot::Region, None);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(!preview.holds(Slot::Region));
        let done = Done {
            key: key.clone(),
            width: 1,
            height: 1,
            rgba: vec![0; 4],
            master: Master::default(),
        };
        preview.done.lock().unwrap()[Slot::Region.lane()] = Some((1, Ok(done)));
        preview.request(Slot::Region, key, image);
        assert_eq!(preview.slots[Slot::Region.lane()].attempt, 2);
        assert!(preview.collect(Slot::Region).is_none());
    }

    /// A frame releases what it didn't ask for or keep, except the edit's whole
    /// photo; a kept slot stays.
    #[test]
    fn a_frame_releases_the_slots_it_did_not_use() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        let _ = preview.worker.stop();
        let key = |part| Key::new(&image, &hdr_recipe(), None, part, 4.);
        for slot in Slot::ALL {
            preview.request(slot, key(Part::Whole(16)), image.clone());
        }
        let running = preview.slots[Slot::BeforeRegion.lane()]
            .cancel
            .clone()
            .unwrap();
        preview.sweep(None);
        assert!(Slot::ALL.iter().all(|s| preview.holds(*s)), "all used");
        preview.request(Slot::Region, key(Part::Whole(16)), image.clone());
        preview.keep(Slot::BeforeWhole);
        preview.sweep(None);
        assert!(preview.holds(Slot::Region) && preview.holds(Slot::BeforeWhole));
        assert!(preview.holds(Slot::Whole), "the edit's whole photo stays");
        assert!(!preview.holds(Slot::BeforeRegion));
        assert!(running.load(Ordering::Relaxed), "its render is cancelled");
        preview.sweep(None);
        assert!(!preview.holds(Slot::Region) && !preview.holds(Slot::BeforeWhole));
        assert!(preview.holds(Slot::Whole));
    }

    /// Only the latest attempt's result counts, even when an older attempt was for
    /// the same key (an edit away and back while it rendered), and a failure goes
    /// when that key is asked for again or renders.
    #[test]
    fn only_the_latest_attempts_result_is_kept() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        let a = Key::new(&image, &hdr_recipe(), None, Part::Whole(16), 4.);
        let b = Key::new(&image, &hdr_recipe(), None, Part::Whole(24), 4.);
        let done = |key: &Key| Done {
            key: key.clone(),
            width: 1,
            height: 1,
            rgba: vec![0; 4],
            master: Master::default(),
        };
        let slot = Slot::Whole;
        let set = |preview: &HdrPreview, outcome| {
            preview.done.lock().unwrap()[slot.lane()] = Some(outcome);
        };
        // A, B and A again: the first A's late failure is not the second A's.
        preview.slots[slot.lane()].requested = Some(a.clone());
        preview.slots[slot.lane()].attempt = 3;
        set(&preview, (1, Err("first A".into())));
        assert!(preview.collect(slot).is_none());
        assert_eq!(preview.failure(slot, &a), None);
        set(&preview, (2, Ok(done(&b))));
        assert!(preview.collect(slot).is_none());
        // The latest attempt's failure is kept for its key and slot alone...
        set(&preview, (3, Err("second A".into())));
        assert!(preview.collect(slot).is_none());
        assert_eq!(preview.failure(slot, &a), Some("second A"));
        assert_eq!(preview.failure(slot, &b), None);
        assert_eq!(preview.failure(Slot::BeforeWhole, &a), None);
        // ...and goes when the key renders.
        set(&preview, (3, Ok(done(&a))));
        assert!(preview.collect(slot).is_some());
        assert_eq!(preview.failure(slot, &a), None);
        // Asking for another key clears it too.
        set(&preview, (3, Err("again".into())));
        assert!(preview.collect(slot).is_none());
        preview.request(slot, b, image);
        assert_eq!(preview.failure(slot, &a), None);
        let _ = preview.stop();
    }

    /// A request renders the master it names; its result is collected for upload.
    #[test]
    fn a_finished_render_is_collected_for_its_request() {
        let ctx = egui::Context::default();
        let (_, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), false);
        let mut preview = HdrPreview::new(ctx);
        let key = Key::new(&image, &hdr_recipe(), None, Part::Whole(16), 4.);
        preview.request(Slot::Whole, key.clone(), image);
        let start = std::time::Instant::now();
        let done = loop {
            if let Some(done) = preview.collect(Slot::Whole) {
                break done;
            }
            assert!(start.elapsed().as_secs() < 10, "no HDR preview");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(done.key, key);
        assert_eq!(preview.failure(Slot::Whole, &key), None);
        let _ = preview.stop();
    }

    /// Visualize HDR colors each pixel by the stop above white its brightest
    /// display channel reaches and leaves light at or below white clear.
    #[test]
    fn the_overlay_colours_light_by_its_stop_above_white() {
        let white = [1.; 3];
        let at = |stops: f32| white.map(|v: f32| v * stops.exp2());
        let shown = overlay(&[at(-1.), white, at(0.5), at(1.5), at(2.5), at(3.5), at(7.)]);
        let pixel = |k: usize| -> [f32; 4] { std::array::from_fn(|c| unhalf(shown[4 * k + c])) };
        assert_eq!(pixel(0), [0.; 4], "below white is clear");
        assert_eq!(pixel(1), [0.; 4], "white is clear");
        for (k, colour) in [(2, 0), (3, 1), (4, 2), (5, 3), (6, 3)] {
            let want = crate::rendered::HDR_STOP_COLORS[colour].map(|c| f32::from(c) / 255.);
            let got = pixel(k);
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() < 2e-3, "pixel {k}: {got:?}");
            }
            assert_eq!(got[3], 1.);
        }
        // A saturated color counts by its brightest channel, not its luminance.
        assert_eq!(unhalf(overlay(&[[1.5, 0.1, 0.1]])[3]), 1.);
    }

    /// The overlay judges the master's channels in ProPhoto primaries, as Lightroom
    /// does and as the threshold view does, so a color beyond sRGB takes the same
    /// stop in both: an sRGB red far above white in linear sRGB but not in ProPhoto
    /// stays clear, and a ProPhoto red 1.3 stops above white (2.3 in linear sRGB) is
    /// blue, not purple.
    #[test]
    fn the_overlay_judges_prophoto_channels_as_the_threshold_view() {
        let from_srgb =
            crate::color::inverse(crate::color::hdr_output::HdrGamut::Rec709.prophoto_to_rgb());
        let srgb_red = crate::color::mul(from_srgb, [1.7, 0., 0.]);
        assert!(srgb_red[0] < 1., "{srgb_red:?}");
        let shown = overlay(&[srgb_red, [2.5, 0.2, 0.2]]);
        let pixel = |k: usize| -> [f32; 4] { std::array::from_fn(|c| unhalf(shown[4 * k + c])) };
        assert_eq!(pixel(0), [0.; 4], "beyond sRGB, within ProPhoto white");
        let blue = crate::rendered::HDR_STOP_COLORS[1].map(|c| f32::from(c) / 255.);
        let got = pixel(1);
        for c in 0..3 {
            assert!((got[c] - blue[c]).abs() < 2e-3, "{got:?}");
        }
    }

    /// The clipping warning's (J) marks of an HDR master, as Lightroom's: each pixel
    /// whose brightest channel is above white in the threshold view's colors for the
    /// display's headroom, each pixel crushed in all three channels in the shadows'
    /// color, the rest clear. With Visualize HDR on too, the light takes its stop's
    /// color, as the view's does.
    #[test]
    fn the_clipping_warning_marks_the_masters_light_and_crushed_shadows() {
        let low = crate::color::srgb_decode(crate::rendered::SHADOW_CLIP);
        let pixels = [
            [0.5; 3],
            [1.5, 0.2, 0.1],
            [3., 0.2, 0.1],
            [7.99, 0.2, 0.1],
            [low; 3],
            [low, 0.5, low],
        ];
        let both = Marks {
            visualize: false,
            clipping: crate::rendered::ClipOverlay {
                highlights: true,
                shadows: true,
            },
        };
        let shown = marks(&pixels, both, 2., 8.);
        let pixel = |k: usize| -> [f32; 4] { std::array::from_fn(|c| unhalf(shown[4 * k + c])) };
        let opaque = |rgb: [u8; 3]| {
            let [r, g, b] = rgb.map(|c| unhalf(half(f32::from(c) / 255.)));
            [r, g, b, 1.]
        };
        use crate::rendered::{ClipOverlay, HDR_STOP_COLORS, HdrLight};
        assert_eq!(pixel(0), [0.; 4]);
        assert_eq!(pixel(1), opaque(HdrLight::WITHIN_COLOR));
        assert_eq!(pixel(2), opaque(HdrLight::BEYOND_COLOR));
        assert_eq!(pixel(3), opaque(HdrLight::BEYOND_COLOR), "at the limit");
        assert_eq!(pixel(4), opaque(ClipOverlay::SHADOW_COLOR));
        assert_eq!(
            pixel(5),
            [0.; 4],
            "one channel above the shadows' threshold"
        );
        assert_eq!(
            marks(&[[f32::NAN; 3]], both, 2., 8.),
            [0; 4],
            "outside the photo"
        );

        let highlights = Marks {
            clipping: crate::rendered::ClipOverlay {
                shadows: false,
                ..both.clipping
            },
            ..both
        };
        assert_eq!(marks(&pixels[4..], highlights, 2., 8.), [0; 8]);
        let visualize = Marks {
            visualize: true,
            ..both
        };
        let shown = marks(&pixels[1..3], visualize, 2., 8.);
        assert_eq!(shown[..4], opaque(HDR_STOP_COLORS[0]).map(half));
        assert_eq!(shown[4..], opaque(HDR_STOP_COLORS[1]).map(half));
    }

    #[test]
    fn halves_round_trip_the_values_shown() {
        // Including values that round up across a power of two.
        for v in [
            0., 1., -0.25, 0.5, 2.5, 7.9, 1e-3, 0.4999, 1.9999, 7.999, -3.9999,
        ] {
            assert!((unhalf(half(v)) - v).abs() <= v.abs() * 1e-3 + 1e-4, "{v}");
        }
    }
}
