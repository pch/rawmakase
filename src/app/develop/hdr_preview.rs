//! Develop's HDR preview (docs/hdr.md#display): the HDR master of an edit with HDR
//! on, shown above SDR white on a display with headroom, in place of its SDR
//! rendition, in every view of the photo Develop draws: Fit, zoomed out, a 100%
//! region, and each side of Before/After and Reference View.
//!
//! Each place the master can show is a [`Slot`]. A whole photo renders on the CPU
//! from a reduced copy of it (twice the size shown, as `develop::preview` makes it),
//! a 100% region from the full photo. One worker renders them, the latest request of
//! each slot only, the edit's region first; asking a slot for something else cancels
//! its render under way. Finished renders are held as ref-counted [`CpuHdrFrame`]
//! buffers of 16-bit float RGBA pixels in extended sRGB, held to the display's
//! headroom by the HDR limit's roll-off, so frontends upload them without coupling
//! the core preview worker to any GUI or GPU renderer type. A result is shown only
//! while it still matches the photo, the edit, the part of it and the headroom it
//! was rendered for; a display change is a view change, never an edit.
//!
//! Visualize HDR and the clipping warning (J) of an HDR edit, as Lightroom's, have
//! slots of their own: the same master, rendered whatever the display, drawn as the
//! color of each pixel's light above SDR white and of its crushed shadows, and left
//! clear elsewhere ([`marks`]).
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::latest::Latest;
use crate::camera_data::CameraImage;
use crate::develop::AiSource;
use crate::model::recipe::Recipe;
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
    pub(in crate::app) const COUNT: usize = SLOTS;
    pub(in crate::app) const ALL: [Slot; SLOTS] = [
        Slot::Region,
        Slot::Whole,
        Slot::BeforeRegion,
        Slot::BeforeWhole,
        Slot::ReferenceRegion,
        Slot::ReferenceWhole,
        Slot::OverlayRegion,
        Slot::OverlayWhole,
    ];
    pub(in crate::app) fn index(self) -> usize {
        self as usize
    }
    fn lane(self) -> usize {
        self as usize
    }
    /// Whether this slot holds an overlay ([`Marks`]) rather than the master.
    pub(in crate::app) fn is_overlay(self) -> bool {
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
/// HDR's stops, or the clipping warning's (J) light above white and crushed shadows;
/// never both, as Lightroom never shows them together
/// ([`crate::app::develop::state::ViewState::set_visualize_hdr`]). A master's own slots
/// draw none.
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
    /// What this key's overlay slot draws.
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

/// A finished CPU-rendered HDR preview frame ready for frontend upload.
#[derive(Debug)]
pub(in crate::app) struct CpuHdrFrame {
    /// Monotonically increasing identifier unique across all slots and renders,
    /// so frontends upload only when a slot's frame changes.
    pub(in crate::app) id: u64,
    pub(in crate::app) width: u32,
    pub(in crate::app) height: u32,
    /// Row-major IEEE 754 binary16 RGBA pixels (4 `u16` values per pixel).
    pub(in crate::app) rgba16f: Vec<u16>,
    /// Whether this frame holds an overlay ([`Marks`]) rather than the master.
    pub(in crate::app) is_overlay: bool,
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

/// A finished preview held in a slot: its key, CPU half-float frame and master.
struct Shown {
    key: Key,
    frame: Arc<CpuHdrFrame>,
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
    next_frame_id: u64,
}

impl HdrPreview {
    pub(in crate::app) fn new(wake: Wake) -> Self {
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
            wake();
        });
        Self {
            worker,
            done,
            slots: Default::default(),
            used: [false; SLOTS],
            next_frame_id: 0,
        }
    }
    /// Stops the worker; a render under way is cancelled and dropped.
    pub(in crate::app) fn stop(&mut self) -> Stopping {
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
    /// Forgets what `slot` was asked for and drops its [`CpuHdrFrame`]: for a view
    /// that is gone, e.g. a 100% region after zooming out.
    pub(in crate::app) fn release(&mut self, slot: Slot) {
        let lane = slot.lane();
        let slot_state = std::mem::take(&mut self.slots[lane]);
        if let Some(cancel) = &slot_state.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        // Attempts keep counting, so a result still on its way is never taken for
        // a later request's.
        self.slots[lane].attempt = slot_state.attempt;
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
    pub(in crate::app) fn sweep(&mut self) {
        for slot in Slot::ALL {
            if !self.used[slot.lane()] && slot != Slot::Whole && self.holds(slot) {
                self.release(slot);
            }
        }
        self.used = [false; SLOTS];
    }
    /// Drains finished worker results across all slots into their shown frames.
    #[allow(dead_code)]
    pub(in crate::app) fn collect(&mut self) {
        for slot in Slot::ALL {
            self.collect_slot(slot);
        }
    }
    /// The finished frame `slot` holds for `key`, collecting any completed render
    /// first; `None` until the render for exactly `key` is ready.
    pub(in crate::app) fn frame(&mut self, slot: Slot, key: &Key) -> Option<Arc<CpuHdrFrame>> {
        self.collect_slot(slot);
        let shown = self.slots[slot.lane()].shown.as_ref()?;
        (&shown.key == key).then(|| Arc::clone(&shown.frame))
    }
    /// The frame currently stored in `slot`, regardless of key: used by frontends
    /// after [`Self::sweep`] to free uploaded textures whose slots were dropped.
    pub(in crate::app) fn current_frame(&self, slot: Slot) -> Option<&Arc<CpuHdrFrame>> {
        self.slots[slot.lane()].shown.as_ref().map(|s| &s.frame)
    }
    /// Takes the worker's result for `slot`: a finished render of its latest
    /// request is stored as a fresh [`CpuHdrFrame`], or that request's failure is
    /// kept for its note. A result of an older attempt is dropped, even one for
    /// the same key: a newer one is on its way.
    fn collect_slot(&mut self, slot: Slot) -> bool {
        let Some((attempt, result)) = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[slot.lane()]
        .take() else {
            return false;
        };
        let state = &mut self.slots[slot.lane()];
        if attempt != state.attempt {
            return false;
        }
        match result {
            Ok(done) => {
                self.next_frame_id += 1;
                let frame = Arc::new(CpuHdrFrame {
                    id: self.next_frame_id,
                    width: done.width,
                    height: done.height,
                    rgba16f: done.rgba,
                    is_overlay: slot.is_overlay(),
                });
                state.failure = None;
                state.shown = Some(Shown {
                    key: done.key,
                    frame,
                    master: done.master,
                });
                true
            }
            Err(e) => {
                state.failure = state.requested.clone().map(|key| (key, e));
                false
            }
        }
    }
    /// Whether `slot` holds the finished preview for `key`.
    pub(in crate::app) fn shows(&self, slot: Slot, key: &Key) -> bool {
        self.slots[slot.lane()]
            .shown
            .as_ref()
            .is_some_and(|shown| &shown.key == key)
    }
    /// The master's value (linear ProPhoto, 1 = graphics white) at normalized
    /// coordinates `uv` (`[0.0, 1.0]` across and down) of the preview `slot` holds
    /// for `key`; `None` off `[0.0, 1.0]`, non-finite, or while `slot` doesn't
    /// hold that preview.
    pub(in crate::app) fn master_at_uv(
        &self,
        slot: Slot,
        key: &Key,
        uv: [f32; 2],
    ) -> Option<[f32; 3]> {
        let shown = self.slots[slot.lane()]
            .shown
            .as_ref()
            .filter(|s| &s.key == key)?;
        let [u, v] = uv;
        let (w, h) = (shown.frame.width, shown.frame.height);
        if !u.is_finite()
            || !v.is_finite()
            || !(0.0..=1.0).contains(&u)
            || !(0.0..=1.0).contains(&v)
            || w == 0
            || h == 0
        {
            return None;
        }
        let x = ((u * w as f32).floor().max(0.) as u32).min(w - 1);
        let y = ((v * h as f32).floor().max(0.) as u32).min(h - 1);
        let p = shown.master.0.get((y * w + x) as usize)?;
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
}

/// The HDR master of the part of `job`'s photo its key names, encoded for the window.
fn render(job: &Job) -> anyhow::Result<Done> {
    let key = &job.key;
    let recipe = key.recipe.checked()?;
    let cancel = rawmakase_cancel::Cancel::new(&job.cancel);
    let ai = key.ai.as_ref();
    // An overlay's master marks the pixels outside the photo, as a threshold view's
    // does, so they are judged as no light; nothing reads its master back.
    if job.slot.is_overlay() {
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
/// white, after the limit's `peak`), RGBA half floats, premultiplied as frontends draw
/// them, as Lightroom draws Visualize HDR and the clipping warning (J) while its SDR
/// preview is off. A pixel whose brightest channel is above white takes the threshold
/// view's color ([`crate::rendered::hdr_highlight`], [`crate::rendered::hdr_clipping_mark`]): its stop's with Visualize HDR,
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
    pixels
        .iter()
        .flat_map(|p| {
            let shown = crate::rendered::hdr_clipping_mark(
                *p,
                marks.clipping.highlights,
                marks.clipping.shadows,
                marks.visualize,
                headroom,
                peak,
            );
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
    use crate::camera_data::Metadata;

    fn blue_image() -> Arc<CameraImage> {
        let (w, h) = (32, 24);
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: vec![[0.12, 0.24, 0.55]; (w * h) as usize].into(),
            metadata: Metadata {
                width: w,
                height: h,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
        })
    }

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
        let image = blue_image();
        let recipe = Recipe::default();
        let key = |headroom| Key::new(&image, &recipe, None, Part::Whole(100), headroom);
        assert_eq!(key(4.), key(4.05));
        assert_ne!(key(4.), key(4.4));
        assert!((key(4.).headroom() - 4.).abs() < 1e-3);
        assert_ne!(
            key(4.),
            Key::new(&image, &recipe, None, Part::Region([0, 0, 100, 100]), 4.)
        );
        let other = blue_image();
        assert_ne!(
            key(4.),
            Key::new(&other, &recipe, None, Part::Whole(100), 4.)
        );
        assert_ne!(key(4.), key(4.).with_marks(VISUALIZE), "an overlay's marks");
        // A closed photo's key keeps its identity: no photo opened later is it.
        let closed = Key::new(&other, &recipe, None, Part::Whole(100), 4.);
        drop(other);
        for _ in 0..8 {
            let next = blue_image();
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
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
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
        let image = blue_image();
        let mut recipe = hdr_recipe();
        recipe.exposure = 3.;
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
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
    /// Unmarked, the same master would light some of them at each.
    #[test]
    fn an_overlay_leaves_the_corners_outside_the_photo_clear() {
        let image = blue_image();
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
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
        let parts = [
            (Slot::OverlayWhole, Part::Whole(16)),
            (Slot::OverlayRegion, Part::Region([0, 0, 6, 4])),
        ];
        let checked = recipe.checked().unwrap();
        let cancel = rawmakase_cancel::Cancel::NEVER;
        for (slot, part) in parts {
            let (judged, unmarked) = match part {
                Part::Whole(edge) => (
                    crate::develop::threshold_master(&image, &checked, None, Err(edge), cancel),
                    crate::develop::render_hdr_preview(&image, &checked, None, edge, cancel),
                ),
                Part::Region(region) => (
                    crate::develop::threshold_master(&image, &checked, None, Ok(region), cancel),
                    crate::develop::render_hdr_region(&image, &checked, None, region, cancel),
                ),
            };
            let (judged, unmarked) = (judged.unwrap(), unmarked.unwrap());
            assert_eq!(judged.pixels.len(), unmarked.pixels.len(), "{part:?}");
            let outside: Vec<usize> = (judged.pixels.iter().enumerate())
                .filter(|(_, p)| p[0].is_nan())
                .map(|(i, _)| i)
                .collect();
            for marks in [all, VISUALIZE] {
                let lit = super::marks(&unmarked.pixels, marks, 1., recipe.hdr.peak());
                assert!(
                    outside.iter().any(|&i| lit[i * 4..i * 4 + 4] != [0; 4]),
                    "{part:?}, {marks:?}: grain lights a corner unmarked"
                );
                let key = Key::new(&image, &recipe, None, part, 1.).with_marks(marks);
                preview.request(slot, key, image.clone());
                let shown = finished(&preview, slot).1.expect("an overlay");
                for &i in &outside {
                    assert_eq!(
                        shown.rgba[i * 4..i * 4 + 4],
                        [0; 4],
                        "{part:?}, {marks:?}, {i}"
                    );
                }
            }
        }
        let _ = preview.stop();
    }

    /// A region renders at 100%: the part of the full photo it names, at its size.
    #[test]
    fn a_region_renders_at_full_size() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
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
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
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
        assert!(!preview.collect_slot(Slot::Whole));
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

    /// A released slot forgets its request and drops its frame, so asking again
    /// renders again, and a result of its earlier request that lands later is dropped.
    #[test]
    fn a_released_slot_drops_its_late_result() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
        let _ = preview.worker.stop();
        let key = Key::new(&image, &hdr_recipe(), None, Part::Region([0, 0, 8, 8]), 4.);
        preview.request(Slot::Region, key.clone(), image.clone());
        let cancel = preview.slots[Slot::Region.lane()].cancel.clone().unwrap();
        assert!(preview.holds(Slot::Region));
        preview.release(Slot::Region);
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
        assert!(!preview.collect_slot(Slot::Region));
    }

    /// A frame releases what it didn't ask for or keep, except the edit's whole
    /// photo; a kept slot stays, and released slots drop their `Arc<CpuHdrFrame>`.
    #[test]
    fn a_frame_releases_the_slots_it_did_not_use() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
        let _ = preview.worker.stop();
        let key = |part| Key::new(&image, &hdr_recipe(), None, part, 4.);
        let whole_key = key(Part::Whole(16));
        for slot in Slot::ALL {
            preview.request(slot, whole_key.clone(), image.clone());
            let attempt = preview.slots[slot.lane()].attempt;
            preview.done.lock().unwrap()[slot.lane()] = Some((
                attempt,
                Ok(Done {
                    key: whole_key.clone(),
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4],
                    master: Master(vec![[half(1.), half(1.), half(1.)]]),
                }),
            ));
        }
        preview.collect();
        let before_region_weak = Arc::downgrade(preview.current_frame(Slot::BeforeRegion).unwrap());
        let whole_weak = Arc::downgrade(preview.current_frame(Slot::Whole).unwrap());
        let running = preview.slots[Slot::BeforeRegion.lane()]
            .cancel
            .clone()
            .unwrap();
        preview.sweep();
        assert!(Slot::ALL.iter().all(|s| preview.holds(*s)), "all used");
        preview.request(Slot::Region, whole_key, image.clone());
        preview.keep(Slot::BeforeWhole);
        preview.sweep();
        assert!(preview.holds(Slot::Region) && preview.holds(Slot::BeforeWhole));
        assert!(preview.holds(Slot::Whole), "the edit's whole photo stays");
        assert!(!preview.holds(Slot::BeforeRegion));
        assert_eq!(
            before_region_weak.strong_count(),
            0,
            "dropped Arc<CpuHdrFrame> on sweep"
        );
        assert!(running.load(Ordering::Relaxed), "its render is cancelled");
        preview.sweep();
        assert!(!preview.holds(Slot::Region) && !preview.holds(Slot::BeforeWhole));
        assert!(preview.holds(Slot::Whole));
        assert_eq!(whole_weak.strong_count(), 1, "Slot::Whole stays pinned");
    }

    /// Only the latest attempt's result counts, even when an older attempt was for
    /// the same key (an edit away and back while it rendered), and a failure goes
    /// when that key is asked for again or renders.
    #[test]
    fn only_the_latest_attempts_result_is_kept() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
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
        assert!(!preview.collect_slot(slot));
        assert_eq!(preview.failure(slot, &a), None);
        set(&preview, (2, Ok(done(&b))));
        assert!(!preview.collect_slot(slot));
        // The latest attempt's failure is kept for its key and slot alone...
        set(&preview, (3, Err("second A".into())));
        assert!(!preview.collect_slot(slot));
        assert_eq!(preview.failure(slot, &a), Some("second A"));
        assert_eq!(preview.failure(slot, &b), None);
        assert_eq!(preview.failure(Slot::BeforeWhole, &a), None);
        // ...and goes when the key renders, bumping frame id.
        set(&preview, (3, Ok(done(&a))));
        let f1 = preview.frame(slot, &a).expect("collected frame");
        assert_eq!(f1.id, 1);
        assert!(!f1.is_overlay);
        assert_eq!(preview.failure(slot, &a), None);
        // A later render gets a strictly greater frame id.
        set(&preview, (3, Ok(done(&a))));
        let f2 = preview.frame(slot, &a).expect("re-collected frame");
        assert!(f2.id > f1.id);
        // Asking for another key clears any failure too.
        set(&preview, (3, Err("again".into())));
        assert!(!preview.collect_slot(slot));
        preview.request(slot, b, image);
        assert_eq!(preview.failure(slot, &a), None);
        let _ = preview.stop();
    }

    /// A request renders the master it names; `frame()` returns the ref-counted
    /// CPU half-float frame directly without any GPU render state.
    #[test]
    fn a_finished_render_is_collected_for_its_request() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
        let key = Key::new(&image, &hdr_recipe(), None, Part::Whole(16), 4.);
        preview.request(Slot::Whole, key.clone(), image);
        let start = std::time::Instant::now();
        let frame = loop {
            if let Some(frame) = preview.frame(Slot::Whole, &key) {
                break frame;
            }
            assert!(start.elapsed().as_secs() < 10, "no HDR preview");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(frame.id > 0);
        assert!(!frame.is_overlay);
        assert!(frame.width > 0 && frame.width.max(frame.height) <= 16);
        assert_eq!(
            frame.rgba16f.len(),
            (frame.width * frame.height * 4) as usize
        );
        assert_eq!(preview.failure(Slot::Whole, &key), None);
        let _ = preview.stop();
    }

    /// `master_at_uv` samples linear ProPhoto master values in normalized `[0, 1]`
    /// coordinates and rejects out-of-range, non-finite, or mismatched-key queries.
    #[test]
    fn master_at_uv_reads_normalized_coordinates_and_bounds() {
        let image = blue_image();
        let mut preview = HdrPreview::new(crate::app::shell::host::noop_wake());
        let _ = preview.worker.stop();
        let key = Key::new(&image, &hdr_recipe(), None, Part::Whole(2), 4.);
        let other = Key::new(&image, &hdr_recipe(), None, Part::Whole(4), 4.);
        preview.request(Slot::Whole, key.clone(), image);
        let attempt = preview.slots[Slot::Whole.lane()].attempt;
        // 2x2 master with four distinct pixels.
        let master = Master(vec![
            [half(0.25), half(0.0), half(0.0)],
            [half(0.0), half(1.5), half(0.0)],
            [half(0.0), half(0.0), half(2.0)],
            [half(4.0), half(4.0), half(4.0)],
        ]);
        preview.done.lock().unwrap()[Slot::Whole.lane()] = Some((
            attempt,
            Ok(Done {
                key: key.clone(),
                width: 2,
                height: 2,
                rgba: vec![0; 16],
                master,
            }),
        ));
        let frame = preview.frame(Slot::Whole, &key).expect("frame ready");
        assert_eq!((frame.width, frame.height), (2, 2));

        let approx = |got: Option<[f32; 3]>, want: [f32; 3]| {
            let g = got.expect("pixel in bounds");
            assert!(
                g.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-2),
                "got {g:?}, want {want:?}"
            );
        };
        approx(
            preview.master_at_uv(Slot::Whole, &key, [0.0, 0.0]),
            [0.25, 0.0, 0.0],
        );
        approx(
            preview.master_at_uv(Slot::Whole, &key, [0.75, 0.25]),
            [0.0, 1.5, 0.0],
        );
        approx(
            preview.master_at_uv(Slot::Whole, &key, [0.25, 0.75]),
            [0.0, 0.0, 2.0],
        );
        approx(
            preview.master_at_uv(Slot::Whole, &key, [1.0, 1.0]),
            [4.0, 4.0, 4.0],
        );

        assert_eq!(preview.master_at_uv(Slot::Whole, &other, [0.5, 0.5]), None);
        assert_eq!(preview.master_at_uv(Slot::Whole, &key, [-0.01, 0.5]), None);
        assert_eq!(preview.master_at_uv(Slot::Whole, &key, [1.01, 0.5]), None);
        assert_eq!(
            preview.master_at_uv(Slot::Whole, &key, [0.5, f32::NAN]),
            None
        );
        assert_eq!(
            preview.master_at_uv(Slot::Whole, &key, [f32::INFINITY, 0.5]),
            None
        );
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
    /// blue-violet, not yellow.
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
