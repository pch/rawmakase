//! The Tone Curve panel's histogram: what the tone curves take in, not what they
//! give out, so a curve being dragged moves over a histogram that stays put.
//!
//! In HDR it goes on above white, as the curves do ([`Recipe::curve_top`]).
//!
//! It is measured from the whole photo [`EDGE`] pixels long
//! ([`crate::develop::quality::curve_input_histogram`]), on a latest-only worker of
//! its own, keyed by the photo and the edit with its tone curves left out
//! ([`Key::new`]): moving a curve never renders it again, and another slider (or
//! Levels, which the curves follow) does. It renders only while the panel shows it;
//! hiding the panel cancels the render and lets go of the photo ([`CurveHistograms::set_shown`]).
//! A result for anything but the latest request is dropped. While the edit's next
//! histogram renders, the last one of the same photo stays; another photo's never
//! shows. Until one of this photo arrives, or when its render fails, the panel
//! shows Develop's own histogram.
use crate::app::worker::latest::Latest;
use crate::camera_data::CameraImage;
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::Recipe;
use crate::rendered::{Histogram, Rendered};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The long edge of the photo the histogram is measured on, as the HDR histogram's
/// ([`super::hdr_histogram::EDGE`]): it has no view to share, so window size never
/// renders it again.
pub const EDGE: u32 = 512;

/// Which curve the histogram and hover frame are measured for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// The Tone Curve panel's global curves.
    Global,
    /// A mask's local point curves (index in `Recipe::masks` and optional session `MaskId`).
    Mask(usize, Option<crate::model::masks::MaskId>),
}

/// What a histogram was measured for: the decoded photo, by its allocation (held
/// weakly, as [`super::hdr_histogram::Key`] holds it), the edit without the
/// measured curve itself, the target curve, and the AI Denoise source it blends in.
#[derive(Clone, Debug)]
pub struct Key {
    image: Weak<CameraImage>,
    recipe: Recipe,
    ai: Option<crate::develop::AiSource>,
    target: Target,
    /// How far the histogram's axis goes: as far as the curve's ([`Recipe::curve_top`]).
    top: f32,
}
impl Key {
    /// The key of `recipe`'s global histogram: `recipe` with the Tone Curve panel's
    /// curves at their defaults (its switch's bypass), which change nothing the curves
    /// take in. Levels are not among them, and stay.
    pub fn new(
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        ai: Option<&crate::develop::AiSource>,
    ) -> Self {
        let mut recipe = recipe.clone();
        recipe.panels.set(Panel::ToneCurve, PanelState::Off);
        // Nor do the HDR limit and the SDR rendition's sliders, which follow the curves.
        let default = crate::model::hdr::HdrSettings::default();
        (recipe.hdr.limit, recipe.hdr.sdr) = (default.limit, default.sdr);
        let recipe = recipe.as_rendered().into_owned();
        Self {
            image: Arc::downgrade(image),
            top: recipe.curve_top(Some(&image.metadata)),
            recipe,
            ai: ai.cloned(),
            target: Target::Global,
        }
    }
    /// How far the histogram's axis goes, and the curve's.
    pub fn top(&self) -> f32 {
        self.top
    }
    /// The key of a mask's local point curve histogram and hover frame: keeps the
    /// global Tone Curve panel enabled (local curves run after it) and clears local
    /// curves and local Color Grading on `mask_index` and every mask after it so
    /// earlier masks `0..mask_index` (whose Point Curves and Color Grading run before
    /// `mask_index`) still feed into `mask_index`'s curve input. Every mask's Point
    /// Color stays: it runs before all Color Grading and curves.
    pub fn for_mask(
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        ai: Option<&crate::develop::AiSource>,
        mask_index: usize,
    ) -> Self {
        let mask_id = recipe.masks.get(mask_index).and_then(|m| m.id);
        let mut recipe = recipe.as_rendered().into_owned();
        if let Some(tail) = recipe.masks.get_mut(mask_index..) {
            for m in tail {
                m.curves = crate::model::masks::LocalCurves::default();
                m.adjust.grading = crate::model::color_grading::ColorGrading::default();
            }
        }
        Self {
            image: Arc::downgrade(image),
            recipe,
            ai: ai.cloned(),
            target: Target::Mask(mask_index, mask_id),
            top: 1.,
        }
    }
    fn same_photo(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.image, &other.image)
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.same_photo(other)
            && self.target == other.target
            && self.recipe == other.recipe
            && self.ai == other.ai
    }
}

/// The measured Tone Curve input: its histogram and the rendered `CurveInput`
/// frame it was counted from, so hovering over the photo can place the pointer's
/// tone on the curve without rendering again.
struct CurveInput {
    histogram: Histogram,
    frame: Rendered,
}

struct Measured {
    key: Key,
    input: CurveInput,
}

struct Job {
    key: Key,
    attempt: u64,
    image: Arc<CameraImage>,
    cancel: Arc<AtomicBool>,
}

/// What the worker hands back for an attempt: the measurement, or why it failed.
type Outcome = (u64, Result<Measured, String>);

/// Renders a job's measurement; [`render`], or a stand-in in tests.
type Render = fn(&Job) -> anyhow::Result<Measured>;

pub struct CurveHistograms {
    worker: Latest<Job>,
    done: Arc<Mutex<Option<Outcome>>>,
    requested: Option<Box<Key>>,
    attempt: u64,
    cancel: Option<Arc<AtomicBool>>,
    measured: Option<Box<Measured>>,
}

impl CurveHistograms {
    pub fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self::with_render(wake, render)
    }
    fn with_render(wake: crate::app::shell::host::Wake, render: Render) -> Self {
        let done: Arc<Mutex<Option<Outcome>>> = Arc::default();
        let out = done.clone();
        let worker = Latest::new(move |job: Job| {
            // A panic is this edit's failure: the panel shows Develop's histogram,
            // and the next edit asks again.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(&job)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the renderer stopped unexpectedly")))
                .map_err(|e| format!("{e:#}"));
            publish(&out, &job, result);
            wake();
        });
        Self {
            worker,
            done,
            requested: None,
            attempt: 0,
            cancel: None,
            measured: None,
        }
    }
    /// Stops the worker; a render under way is cancelled and dropped.
    pub fn stop(&mut self) -> crate::app::task::lifecycle::Stopping {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.worker.stop()
    }
    /// Asks for the histogram of `key`, unless it was asked for already; a render of
    /// the earlier request is cancelled.
    fn request(&mut self, key: Key, image: Arc<CameraImage>) {
        if self.requested.as_deref() == Some(&key) {
            return;
        }
        if let Some(old) = self.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.requested = Some(Box::new(key.clone()));
        self.attempt += 1;
        self.cancel = Some(cancel.clone());
        self.worker.submit(Job {
            key,
            attempt: self.attempt,
            image,
            cancel,
        });
    }
    /// Takes the worker's result, if it is the latest request's. A failure keeps
    /// nothing of it: the panel falls back to Develop's histogram.
    fn collect(&mut self) {
        let Some((attempt, result)) = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        if attempt != self.attempt || self.requested.is_none() {
            return;
        }
        match result {
            Ok(measured) => self.measured = Some(Box::new(measured)),
            Err(e) => {
                log::warn!("The Tone Curve's histogram failed: {e}");
                self.measured = None;
            }
        }
    }
    /// Asks for `key`'s input and returns what shows meanwhile: `key`'s own
    /// histogram, or an earlier edit's of the same photo while it renders;
    /// `None` before any of this photo, and after a failure.
    ///
    /// The frame beside it is `key`'s own and only its own, for reading the
    /// pixel under the pointer: an earlier edit's may be cropped, rotated or
    /// exposed differently, so its pixels don't sit under the pointer.
    pub fn shown(
        &mut self,
        key: Key,
        image: Arc<CameraImage>,
    ) -> Option<(&Histogram, Option<&Rendered>)> {
        self.collect();
        // Another photo's or another curve target's histogram is never shown, nor one
        // over another axis (HDR was switched), so it isn't kept either.
        if self.measured.as_ref().is_some_and(|m| {
            !m.key.same_photo(&key) || m.key.target != key.target || m.key.top != key.top
        }) {
            self.measured = None;
        }
        let current = self.measured.as_ref().is_some_and(|m| m.key == key);
        self.request(key, image);
        self.measured
            .as_ref()
            .map(|m| (&m.input.histogram, current.then_some(&m.input.frame)))
    }
    /// Sets whether the Tone Curve histogram is currently shown. When hidden
    /// (`false`: panel closed, Develop left, photo closed or still opening),
    /// cancels any render under way and drops what was asked for, measured, or
    /// waiting in `done`, so no photo or AI Denoise source outlives its use
    /// here. Attempts keep counting, so a late result is never taken for a
    /// later request's.
    pub fn set_shown(&mut self, shown: bool) {
        if shown {
            return;
        }
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.requested = None;
        self.measured = None;
        self.done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
    /// Whether no request, cancel token, or cached measurement is currently held.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_released(&self) -> bool {
        self.requested.is_none() && self.measured.is_none() && self.cancel.is_none()
    }
}

/// Hands `job`'s result over, unless it was cancelled. [`CurveHistograms::set_shown`]
/// cancels before it empties `done` under the same lock, so a result finished
/// after hiding never stays there holding the photo.
fn publish(done: &Mutex<Option<Outcome>>, job: &Job, result: Result<Measured, String>) {
    let mut done = done
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !job.cancel.load(Ordering::Relaxed) {
        *done = Some((job.attempt, result));
    }
}

/// Accumulates 8-bit coverage weights (`0..=255` as `u32`) per bin so small or
/// feathered masks keep non-zero histogram bins.
fn weighted_histogram(frame: &Rendered, weights: Option<&[u8]>) -> Histogram {
    let mut bins = [[0u32; 256]; 3];
    if let Some(w) = weights
        && w.len() == frame.pixels.len()
    {
        for (p, &weight) in frame.pixels.iter().zip(w) {
            if weight == 0 {
                continue;
            }
            let weight = u32::from(weight);
            for c in 0..3 {
                let b = crate::rendered::unit_to_u8(p[c]) as usize;
                bins[c][b] = bins[c][b].saturating_add(weight);
            }
        }
    }
    Histogram {
        bins,
        ..Histogram::EMPTY
    }
}

/// The histogram and frame of what the curves take in, of the photo and edit `job` names.
fn render(job: &Job) -> anyhow::Result<Measured> {
    let recipe = job.key.recipe.checked()?;
    let cancel = rawmakase_cancel::Cancel::new(&job.cancel);
    let ai = job.key.ai.as_ref();
    let (frame, histogram) = match job.key.target {
        Target::Global => {
            let frame =
                crate::develop::quality::curve_input_frame(&job.image, &recipe, ai, EDGE, cancel)?;
            let histogram = frame.histogram_to(job.key.top);
            (frame, histogram)
        }
        Target::Mask(mask_index, _) => {
            let (frame, weights) = crate::develop::quality::local_curve_input_with_weights(
                &job.image, &recipe, ai, mask_index, EDGE, cancel,
            )?;
            let histogram = weighted_histogram(&frame, weights.as_deref());
            (frame, histogram)
        }
    };
    Ok(Measured {
        key: job.key.clone(),
        input: CurveInput { histogram, frame },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo() -> Arc<CameraImage> {
        let (width, height) = (16, 12);
        Arc::new(CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: vec![[0.02, 0.08, 0.35]; (width * height) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width,
                height,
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
            infrared: Default::default(),
        })
    }

    /// An HDR edit's histogram is of what its curves take in: light above white lies above
    /// white's place on their axis, where SDR has it all below its end.
    #[test]
    fn an_hdr_edits_histogram_goes_on_above_white() {
        let image = photo();
        let mut recipe = Recipe {
            exposure: 2.5,
            ..Default::default()
        };
        let brightest = |recipe: &Recipe| {
            let job = Job {
                key: Key::new(&image, recipe, None),
                attempt: 1,
                image: image.clone(),
                cancel: Arc::default(),
            };
            let measured = render(&job).unwrap();
            let bins = measured.input.histogram.bins[2];
            let frame = measured.input.frame.pixels[0][2];
            (bins.iter().rposition(|n| *n > 0).unwrap(), frame)
        };
        let (_, sdr) = brightest(&recipe);
        assert!(sdr <= 1., "{sdr}");
        recipe.hdr.enabled = true;
        let (bin, hdr) = brightest(&recipe);
        assert!(hdr > 1.2, "{hdr}");
        let place = hdr / crate::color::curve::TOP * 255.;
        assert!((bin as f32 - place).abs() <= 1., "{bin} {place}");
        // The limit and the SDR rendition's sliders come after the curves.
        let mut limited = recipe.clone();
        limited.hdr.limit = 2.;
        limited.hdr.sdr.brightness = 0.5;
        assert!(Key::new(&image, &limited, None) == Key::new(&image, &recipe, None));
    }

    /// Waits at most ten seconds for the worker's result.
    fn finished(h: &CurveHistograms) {
        let start = std::time::Instant::now();
        while h.done.lock().unwrap().is_none() {
            assert!(start.elapsed().as_secs() < 10, "no curve histogram");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn measured(key: &Key, level: usize) -> Measured {
        let mut histogram = Histogram::EMPTY;
        histogram.bins[0][level] = 1;
        Measured {
            key: key.clone(),
            input: CurveInput {
                histogram,
                frame: Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[level as f32 / 255.; 3]],
                },
            },
        }
    }

    /// Moving any tone curve leaves the key, so the histogram, as it was; Levels and
    /// the other sliders, which change what the curves take in, do not.
    #[test]
    fn only_the_curves_leave_the_key_as_it_was() {
        let image = photo();
        let plain = Recipe::default();
        let key = Key::new(&image, &plain, None);
        let mut curved = plain.clone();
        curved.curve.points = vec![[0., 0.], [0.25, 0.6], [1., 1.]];
        curved.effects.channels[0].points = vec![[0., 0.2], [1., 1.]];
        curved.effects.parametric = [40., -20., 10., -30.];
        curved.effects.splits = [0.2, 0.5, 0.8];
        curved.curve_saturation = 50.;
        assert_eq!(Key::new(&image, &curved, None), key);
        let mut switched = curved;
        switched.panels.set(Panel::ToneCurve, PanelState::Off);
        assert_eq!(Key::new(&image, &switched, None), key);
        let mut levels = plain.clone();
        levels.black_point = 0.1;
        assert_ne!(Key::new(&image, &levels, None), key);
        let mut brighter = plain;
        brighter.exposure = 1.;
        assert_ne!(Key::new(&image, &brighter, None), key);
    }

    /// The histogram counts what the curves take in: a curve that darkens the
    /// photo renders the same histogram, while its output histogram moves.
    #[test]
    fn a_curve_does_not_move_its_input_histogram() {
        let image = photo();
        use rawmakase_cancel::Cancel;
        let histogram = |r: &Recipe| {
            let r = r.checked().unwrap();
            crate::develop::quality::curve_input_histogram(&image, &r, None, EDGE, Cancel::NEVER)
                .unwrap()
        };
        let output = |r: &Recipe| {
            crate::develop::render(&image, &r.checked().unwrap(), EDGE, Cancel::NEVER)
                .unwrap()
                .histogram()
        };
        let plain = Recipe::default();
        let mut dark = plain.clone();
        dark.curve.points = vec![[0., 0.], [1., 0.3]];
        let input = histogram(&plain);
        assert!(input.bins.iter().flatten().any(|n| *n > 0));
        assert_eq!(histogram(&dark).bins, input.bins);
        assert_ne!(output(&dark).bins, output(&plain).bins, "the curve renders");
    }

    /// An HDR edit of a photo without color data has no profile to render its HDR master
    /// with, only its SDR rendition: the curves' axis, so the histogram's, and a sampled
    /// pixel's end at white.
    #[test]
    fn curves_end_at_white_where_no_hdr_master_renders() {
        let mut bare = Arc::into_inner(photo()).unwrap();
        bare.metadata.cam_xyz = [[0.; 3]; 3];
        let mut r = Recipe {
            exposure: 2.5,
            ..Default::default()
        };
        r.hdr.enabled = true;
        for (image, top) in [(photo(), crate::color::curve::TOP), (Arc::new(bare), 1.)] {
            assert_eq!(Key::new(&image, &r, None).top(), top);
            let cancel = rawmakase_cancel::Cancel::NEVER;
            let sample = crate::develop::quality::targeted_sample(&image, &r, 0.5, 0.5, cancel);
            assert_eq!(sample.unwrap().curve_top, top);
        }
    }

    /// Switching HDR changes the curves' axis: the histogram over the other one doesn't
    /// stand in while the new one renders.
    #[test]
    fn a_histogram_over_another_axis_never_shows() {
        let image = photo();
        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let _ = h.worker.stop();
        let sdr = Key::new(&image, &Recipe::default(), None);
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        let hdr = Key::new(&image, &r, None);
        assert_eq!((sdr.top(), hdr.top()), (1., crate::color::curve::TOP));
        h.shown(sdr.clone(), image.clone());
        *h.done.lock().unwrap() = Some((1, Ok(measured(&sdr, 1))));
        assert!(h.shown(sdr, image.clone()).is_some());
        assert!(h.shown(hdr, image).is_none());
    }

    /// A request renders once per key; a result of an earlier request is dropped,
    /// the earlier edit's histogram of the same photo stays while the next renders,
    /// and another photo never shows this one's.
    #[test]
    fn a_stale_or_other_photos_histogram_never_shows() {
        let image = photo();
        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let a = Key::new(&image, &Recipe::default(), None);
        assert!(h.shown(a.clone(), image.clone()).is_none());
        finished(&h);
        assert!(h.shown(a.clone(), image.clone()).is_some());
        // Asked again for the same key: nothing renders.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(h.done.lock().unwrap().is_none());
        let _ = h.stop();

        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let _ = h.worker.stop();
        let brighter = Recipe {
            exposure: 1.,
            ..Default::default()
        };
        let b = Key::new(&image, &brighter, None);
        h.shown(a.clone(), image.clone());
        let first = h.cancel.clone().unwrap();
        h.shown(b.clone(), image.clone());
        assert!(
            first.load(Ordering::Relaxed),
            "the earlier render is cancelled"
        );
        // A's late result is not B's.
        *h.done.lock().unwrap() = Some((1, Ok(measured(&a, 1))));
        assert!(h.shown(b.clone(), image.clone()).is_none());
        *h.done.lock().unwrap() = Some((2, Ok(measured(&b, 2))));
        assert_eq!(h.shown(b, image.clone()).unwrap().0.bins[0][2], 1);
        // Back to A: B's stays meanwhile.
        assert_eq!(h.shown(a, image).unwrap().0.bins[0][2], 1);
        // A replaced photo is another photo.
        let replaced = photo();
        let other = Key::new(&replaced, &Recipe::default(), None);
        assert!(h.shown(other, replaced).is_none());
    }

    /// Only the asked-for edit's own frame is handed out for reading the pixel
    /// under the pointer: an earlier edit's (another crop, say) stands in for the
    /// histogram alone while the new one renders.
    #[test]
    fn only_the_edits_own_frame_is_read_under_the_pointer() {
        let image = photo();
        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let _ = h.worker.stop();
        let a = Key::new(&image, &Recipe::default(), None);
        h.shown(a.clone(), image.clone());
        *h.done.lock().unwrap() = Some((1, Ok(measured(&a, 1))));
        assert!(h.shown(a, image.clone()).unwrap().1.is_some());
        let cropped = Recipe {
            crop: [0., 0., 0.5, 1.],
            ..Default::default()
        };
        let b = Key::new(&image, &cropped, None);
        let (histogram, frame) = h.shown(b.clone(), image.clone()).unwrap();
        assert_eq!(histogram.bins[0][1], 1, "A's histogram stands in");
        assert!(frame.is_none(), "but not A's pixels");
        *h.done.lock().unwrap() = Some((2, Ok(measured(&b, 2))));
        let (_, frame) = h.shown(b, image).unwrap();
        assert_eq!(frame.unwrap().pixels[0], [2. / 255.; 3]);
    }

    /// Hiding the panel cancels the render and lets go of the photo's key,
    /// result and a late completion; the next ask renders again.
    #[test]
    fn a_frame_without_the_panel_lets_go_of_the_histogram() {
        let image = photo();
        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let _ = h.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        h.shown(key.clone(), image.clone());
        *h.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        assert!(h.shown(key.clone(), image.clone()).is_some());
        h.set_shown(true);
        assert!(h.measured.is_some(), "kept while shown");
        let cancel = h.cancel.clone().unwrap();
        h.set_shown(false);
        assert!(cancel.load(Ordering::Relaxed), "the render is cancelled");
        assert!(h.requested.is_none() && h.measured.is_none());
        // A late completion is dropped when hidden, not kept.
        *h.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        h.set_shown(false);
        assert!(h.done.lock().unwrap().is_none());
        // A render that finishes after hiding cancelled it publishes nothing.
        let job = Job {
            key: key.clone(),
            attempt: 1,
            image: image.clone(),
            cancel,
        };
        publish(&h.done, &job, Ok(measured(&key, 1)));
        assert!(h.done.lock().unwrap().is_none());
        // Shown again: asked for anew, nothing of the earlier result.
        assert!(h.shown(key, image).is_none());
        assert!(h.requested.is_some());
    }

    /// A render that fails or panics shows nothing of it, and the worker takes the
    /// next edit.
    #[test]
    fn a_failed_or_panicking_render_falls_back() {
        fn panics(_: &Job) -> anyhow::Result<Measured> {
            panic!("boom")
        }
        let image = photo();
        let mut h = CurveHistograms::with_render(crate::app::shell::host::noop_wake(), panics);
        let key = Key::new(&image, &Recipe::default(), None);
        assert!(h.shown(key.clone(), image.clone()).is_none());
        finished(&h);
        assert!(h.shown(key, image.clone()).is_none());
        let next = Recipe {
            exposure: 0.5,
            ..Default::default()
        };
        h.shown(Key::new(&image, &next, None), image.clone());
        finished(&h);
        assert!(h.done.lock().unwrap().is_some(), "the worker survived");
        let _ = h.stop();
        // A cancelled render stops with an error.
        let job = Job {
            key: Key::new(&image, &Recipe::default(), None),
            attempt: 1,
            image,
            cancel: Arc::new(AtomicBool::new(true)),
        };
        assert!(render(&job).is_err());
    }

    #[test]
    fn mask_curve_histogram_key_clears_selected_and_later_masks_and_handles_panel_off() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskId, MaskShape};
        let image = photo();
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })
        };
        let r = Recipe {
            masks: vec![
                MaskGroup {
                    id: Some(MaskId::new(1, std::num::NonZeroU64::new(1).unwrap())),
                    components: vec![line()],
                    ..Default::default()
                },
                MaskGroup {
                    id: Some(MaskId::new(1, std::num::NonZeroU64::new(2).unwrap())),
                    components: vec![line()],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // Editing mask 1's own curve or Color Grading leaves Key::for_mask(1) unchanged
        // (mask 1's curve runs before mask 1's Color Grading).
        let k1 = Key::for_mask(&image, &r, None, 1);
        let mut edited_self = r.clone();
        edited_self.masks[1].curves.master.points = vec![[0., 0.], [0.5, 0.8], [1., 1.]];
        edited_self.masks[1].adjust.grading.highlights = [0.1, 0.7, 0.3];
        assert_eq!(Key::for_mask(&image, &edited_self, None, 1), k1);

        // Editing mask 0's curve or Color Grading DOES change Key::for_mask(1),
        // because mask 0's curve and Color Grading run before mask 1.
        let mut edited_earlier = r.clone();
        edited_earlier.masks[0].curves.master.points = vec![[0., 0.], [0.5, 0.8], [1., 1.]];
        assert_ne!(Key::for_mask(&image, &edited_earlier, None, 1), k1);
        let mut graded_earlier = r.clone();
        graded_earlier.masks[0].adjust.grading.shadows = [0.6, 0.5, -0.2];
        assert_ne!(Key::for_mask(&image, &graded_earlier, None, 1), k1);

        // Global Tone Curve stays in Key::for_mask (unlike Key::new).
        let mut global_curve = r.clone();
        global_curve.curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
        assert_ne!(Key::for_mask(&image, &global_curve, None, 1), k1);

        // Panel::Masks == Off must not panic when building Key::for_mask.
        let mut masks_off = r.clone();
        masks_off.panels.set(Panel::Masks, PanelState::Off);
        let k_off = Key::for_mask(&image, &masks_off, None, 1);
        assert!(k_off.recipe.masks.is_empty());

        // Switching target clears `measured` immediately.
        let mut h = CurveHistograms::new(crate::app::shell::host::noop_wake());
        let _ = h.worker.stop();
        let k0 = Key::for_mask(&image, &r, None, 0);
        h.shown(k0.clone(), image.clone());
        *h.done.lock().unwrap() = Some((1, Ok(measured(&k0, 10))));
        assert!(h.shown(k0, image.clone()).is_some());
        assert!(h.shown(k1, image.clone()).is_none());

        // Weighted histogram preserves feathered coverage (e.g. weight=1) without dropping to zero.
        let small = Rendered {
            width: 2,
            height: 1,
            pixels: vec![[0.5, 0.5, 0.5], [0.2, 0.2, 0.2]],
        };
        let hist = weighted_histogram(&small, Some(&[1, 0]));
        assert_eq!(hist.bins[0][crate::rendered::unit_to_u8(0.5) as usize], 1);
        assert_eq!(hist.bins[0][crate::rendered::unit_to_u8(0.2) as usize], 0);

        // End-to-end mask histogram render succeeds (including with a LuminanceRange sub-mask).
        let mut range_r = r;
        range_r.masks[0]
            .components
            .push(MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.0,
                high: 1.0,
                falloff: [0.1, 0.1],
            }));
        let job = Job {
            key: Key::for_mask(&image, &range_r, None, 0),
            attempt: 1,
            image,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let m = render(&job).unwrap();
        assert!(m.input.histogram.bins.iter().flatten().any(|&v| v > 0));
    }

    #[test]
    fn mask_curve_histogram_handles_cropped_and_straightened_range_masks() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let (width, height) = (1024, 683);
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: vec![[0.2, 0.35, 0.5]; (width * height) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width,
                height,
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
            infrared: Default::default(),
        });
        let range_mask = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.0,
                high: 1.0,
                falloff: [0.1, 0.1],
            })],
            ..Default::default()
        };
        // Previously triggered OOB panic (crop [0.1, 0.1, 0.9, 0.9], straighten 0.2°)
        // and 1 px width shear (portrait crop [0.0, 0.0, 0.4, 0.75]).
        for (crop, straighten) in [
            ([0.1, 0.1, 0.9, 0.9], 0.0),
            ([0.0, 0.0, 0.4, 0.75], 0.0),
            ([0.0, 0.0, 1.0, 1.0], 0.2),
        ] {
            let r = Recipe {
                crop,
                straighten,
                masks: vec![range_mask.clone()],
                ..Default::default()
            };
            let job = Job {
                key: Key::for_mask(&image, &r, None, 0),
                attempt: 1,
                image: image.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            };
            let m = render(&job).unwrap();
            assert!(
                m.input.histogram.bins.iter().flatten().any(|&v| v > 0),
                "expected non-empty histogram for crop={crop:?} straighten={straighten}"
            );
        }
    }

    #[test]
    fn mask_curve_histogram_uses_2x_ai_upscale_source() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let image = photo();
        let (w2, h2) = (image.width * 2, image.height * 2);
        let mut up_meta = image.metadata.clone();
        up_meta.width = w2;
        up_meta.height = h2;
        let make_upscaled = |rgb: [f32; 3]| {
            let mut up = CameraImage {
                recovered: Default::default(),
                width: w2,
                height: h2,
                pixels: vec![rgb; (w2 * h2) as usize].into(),
                metadata: up_meta.clone(),
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            };
            up.pixels.share();
            let _ = up.recovered.set(Arc::new(up.clone()));
            crate::develop::AiSource::upscale(Arc::new(up))
        };
        let ai_bright = make_upscaled([0.6, 0.6, 0.6]);
        let ai_dark = make_upscaled([0.05, 0.05, 0.05]);
        let mask = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })],
            ..Default::default()
        };
        let mut r = Recipe {
            masks: vec![mask],
            ..Default::default()
        };
        r.ai_upscale.enabled = true;

        let bright_job = Job {
            key: Key::for_mask(&image, &r, Some(&ai_bright), 0),
            attempt: 1,
            image: image.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let dark_job = Job {
            key: Key::for_mask(&image, &r, Some(&ai_dark), 0),
            attempt: 2,
            image,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let bright_m = render(&bright_job).unwrap();
        let dark_m = render(&dark_job).unwrap();
        assert_eq!(
            (bright_m.input.frame.width, bright_m.input.frame.height),
            (dark_m.input.frame.width, dark_m.input.frame.height)
        );
        let peak_bin = |hist: &Histogram| {
            hist.bins[0]
                .iter()
                .enumerate()
                .max_by_key(|&(_, count)| count)
                .unwrap()
                .0
        };
        assert!(
            peak_bin(&bright_m.input.histogram) > peak_bin(&dark_m.input.histogram) + 40,
            "local_curve_input_with_weights must sample the 2× AI Upscale pixel colors at equal frame size"
        );
    }
}
