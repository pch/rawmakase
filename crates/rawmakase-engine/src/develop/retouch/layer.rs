//! The retouched camera image: the highlight-recovered image with every red eye
//! correction, then every Heal, Clone and Generate operation, applied in order.
//! Previews keep it between renders and, when operations change, recompute only the
//! 256-pixel tiles those changes reach; exports build it at once.
//!
//! A Generate operation's patch is resolved here, for every caller alike (preview,
//! export, Library previews, measurement): one that can't be provided fails the
//! render with its reason, and the photo never renders without it.
use super::{
    RetouchOp,
    heal::{self, PixelRect},
};
use crate::model::image_frame::ImageFrame;
use crate::{
    camera_data::CameraImage,
    develop::{recipe::Denoise, red_eye},
    model::red_eye::RedEyeOp,
};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

const TILE: i32 = 256;
/// The soft edge Heal and Clone render with: Camera Raw's.
const FEATHER: heal::FeatherProfile = heal::FeatherProfile::Measured;

/// The operations that change the camera image's pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Retouching<'a> {
    pub(crate) red_eye: &'a [RedEyeOp],
    pub(crate) retouch: &'a [RetouchOp],
}
impl<'a> Retouching<'a> {
    pub(crate) fn of(r: &'a crate::model::recipe::Recipe) -> Self {
        Self {
            red_eye: &r.red_eye,
            retouch: &r.retouch,
        }
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.red_eye.is_empty() && self.retouch.is_empty()
    }
    /// Every operation placed on one image, in the order they apply: red eye first, so
    /// a heal copying from an eye copies the corrected pupil. Where they write and
    /// read only: Generate operations' patches are not resolved.
    fn placed(&self, frame: &ImageFrame) -> Vec<Step> {
        let eyes = self
            .red_eye
            .iter()
            .map(|op| Step::Eye(red_eye::Placed::new(op, frame)));
        let heals = self
            .retouch
            .iter()
            .map(|op| Step::Heal(heal::Placed::new(op, frame, FEATHER)));
        eyes.chain(heals).collect()
    }
    /// [`Self::placed`], with each Generate operation's patch resolved, ready to
    /// apply; fails when a patch can't be provided.
    fn steps(&self, frame: &ImageFrame) -> Result<Vec<Step>> {
        let mut steps = self.placed(frame);
        let mut ops = self.retouch.iter();
        for step in steps.iter_mut().skip(self.red_eye.len()) {
            let op = ops.next().expect("a step per operation");
            if let (Step::Heal(placed), Some(patch)) = (step, &op.patch) {
                let pixels = super::patch::resolve(patch)?;
                let p = std::mem::replace(placed, heal::Placed::new(op, frame, FEATHER));
                *placed = p.with_patch(pixels, frame);
            }
        }
        Ok(steps)
    }
    /// Destination rectangles of the operations that differ between `self` and
    /// `other`, compared position by position within each list.
    fn changed(&self, other: &Retouching, frame: &ImageFrame) -> Vec<PixelRect> {
        fn diff<T: PartialEq>(a: &[T], b: &[T], dest: impl Fn(&T) -> PixelRect) -> Vec<PixelRect> {
            (0..a.len().max(b.len()))
                .filter(|i| a.get(*i) != b.get(*i))
                .flat_map(|i| {
                    [a.get(i), b.get(i)]
                        .into_iter()
                        .flatten()
                        .map(&dest)
                        .collect::<Vec<_>>()
                })
                .collect()
        }
        let mut rects = diff(self.red_eye, other.red_eye, |op| {
            red_eye::Placed::new(op, frame).dest()
        });
        let dest = |op: &RetouchOp| heal::Placed::new(op, frame, FEATHER).dest();
        rects.extend(diff(self.retouch, other.retouch, dest));
        rects
    }
}
/// One operation placed on an image.
enum Step {
    Eye(red_eye::Placed),
    Heal(heal::Placed),
}
impl Step {
    /// Pixels the operation writes.
    fn dest(&self) -> PixelRect {
        match self {
            Step::Eye(p) => p.dest(),
            Step::Heal(p) => p.dest(),
        }
    }
    /// Pixels the operation reads.
    fn reads(&self) -> [PixelRect; 2] {
        match self {
            // Each pixel is corrected from its own value.
            Step::Eye(p) => [p.dest(); 2],
            Step::Heal(p) => p.reads(),
        }
    }
    fn apply(&self, im: &mut CameraImage) {
        match self {
            Step::Eye(p) => p.apply(im),
            Step::Heal(p) => {
                heal::apply(im, p);
            }
        }
    }
}

/// `base` with the operations applied, built from scratch (exports); fails when a
/// Generate operation's patch can't be provided.
pub(crate) fn apply(base: &CameraImage, ops: Retouching) -> Result<CameraImage> {
    let frame = ImageFrame::new(base);
    let steps = ops.steps(&frame)?;
    let mut out = base.clone();
    out.recovered = Default::default();
    for step in steps {
        step.apply(&mut out);
    }
    Ok(out)
}
/// Tiles, as (column, row), covering a pixel rectangle.
fn tiles(rect: &PixelRect) -> impl Iterator<Item = (i32, i32)> + use<> {
    let (x0, y0) = (rect[0].max(0) / TILE, rect[1].max(0) / TILE);
    let (x1, y1) = ((rect[2] - 1).max(0) / TILE, (rect[3] - 1).max(0) / TILE);
    (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (x, y)))
}
fn touches(dirty: &BTreeSet<(i32, i32)>, rect: &PixelRect) -> bool {
    rect[2] > rect[0] && rect[3] > rect[1] && tiles(rect).any(|t| dirty.contains(&t))
}
/// Tiles that must be recomputed when `before` becomes `after`: those of changed
/// operations, then, until nothing changes, those written by any operation that reads
/// or writes a dirty tile, and those an operation that reruns reads where a later
/// operation wrote: outside dirty tiles the image holds every operation's result,
/// and the rerun must read what was there before the later ones. Recomputing
/// exactly these tiles, and rerunning the operations that touch them in order,
/// gives the same image as starting over.
pub(crate) fn dirty_tiles(
    frame: &ImageFrame,
    before: Retouching,
    after: Retouching,
) -> BTreeSet<(i32, i32)> {
    let mut dirty = BTreeSet::new();
    for rect in before.changed(&after, frame) {
        dirty.extend(tiles(&rect));
    }
    let placed = after.placed(frame);
    // The last operation that writes each tile.
    let mut last = std::collections::BTreeMap::new();
    for (i, p) in placed.iter().enumerate() {
        for t in tiles(&p.dest()) {
            last.insert(t, i);
        }
    }
    loop {
        let size = dirty.len();
        for (i, p) in placed.iter().enumerate() {
            let reads = p.reads();
            if reads.iter().any(|r| touches(&dirty, r)) {
                dirty.extend(tiles(&p.dest()));
                for r in reads.iter().filter(|r| r[2] > r[0] && r[3] > r[1]) {
                    dirty.extend(tiles(r).filter(|t| last.get(t).is_some_and(|l| *l > i)));
                }
            }
        }
        if dirty.len() == size {
            return dirty;
        }
    }
}
/// Pixel rectangles of `tiles`, clipped to a `width` × `height` image.
fn tile_rects(tiles: &BTreeSet<(i32, i32)>, width: u32, height: u32) -> Vec<PixelRect> {
    tiles
        .iter()
        .map(|(x, y)| {
            [
                x * TILE,
                y * TILE,
                ((x + 1) * TILE).min(width as i32),
                ((y + 1) * TILE).min(height as i32),
            ]
        })
        .filter(|r| r[2] > r[0] && r[3] > r[1])
        .collect()
}
/// The preview's retouched image, updated incrementally.
#[derive(Default)]
pub(crate) struct RetouchCache {
    /// Source image the retouched result was built from, held weakly so the cache
    /// never keeps the decode alive after the caller drops it.
    base: Option<crate::develop::stage_cache::Same<CameraImage>>,
    ops: Vec<RetouchOp>,
    red_eye: Vec<RedEyeOp>,
    image: Option<Arc<CameraImage>>,
    /// The previous image (weakly, so its pixels are freed) and the rectangles where
    /// the current one differs from it.
    change: Option<(Weak<CameraImage>, Vec<PixelRect>)>,
    /// The last Color and luminance noise reduction: its source (weakly), settings and result.
    denoised: Option<(
        crate::develop::stage_cache::Same<CameraImage>,
        Denoise,
        Arc<CameraImage>,
    )>,
    /// How many noise-reduced images `denoised` has held, so a caller can tell a new
    /// one from the one it saw before ([`Self::denoised_count`]).
    made: u64,
}
impl RetouchCache {
    /// `base` with `ops` applied. The previous result is reused where no change
    /// reaches it.
    pub(crate) fn get(
        &mut self,
        base: &Arc<CameraImage>,
        ops: Retouching,
        cancel: Cancel<'_>,
    ) -> Result<Arc<CameraImage>> {
        // No spots (Before, or a recipe without any) is the photo itself, and
        // leaves what was built: going back to the spots costs nothing, where
        // rebuilding them all (an AI spot's matching at full size) takes long.
        let same_base = self.base.as_ref().is_some_and(|b| b.is(base));
        if ops.is_empty() {
            // The photo itself isn't what the last change made, so that change
            // can't be laid over it. Another photo's retouched image is let go
            // of, as before.
            self.change = None;
            if !same_base {
                self.base = None;
                self.image = None;
                self.change = None;
                self.ops.clear();
                self.red_eye.clear();
            }
            return Ok(base.clone());
        }
        let previous = self.image.clone().unwrap_or_else(|| base.clone());
        let previous_ops = if same_base {
            Retouching {
                red_eye: &self.red_eye,
                retouch: &self.ops,
            }
        } else {
            Retouching::default()
        };
        if same_base && previous_ops == ops {
            return Ok(previous);
        }
        let frame = ImageFrame::new(base);
        // Resolved before anything changes, so a patch that can't be provided
        // leaves the cache as it was.
        let steps = ops.steps(&frame)?;
        let dirty = dirty_tiles(&frame, previous_ops, ops);
        let rects = tile_rects(&dirty, base.width, base.height);
        let image = {
            let start = if same_base { &previous } else { base };
            let mut out = CameraImage::clone(start);
            out.recovered = Default::default();
            // Back to the recovered pixels in dirty tiles, then rerun what reaches them.
            let width = base.width as usize;
            for r in &rects {
                for y in r[1]..r[3] {
                    let row = y as usize * width;
                    let (a, b) = (row + r[0] as usize, row + r[2] as usize);
                    out.pixels[a..b].copy_from_slice(&base.pixels[a..b]);
                }
            }
            for step in steps {
                cancel.check("Render superseded")?;
                if step.reads().iter().any(|r| touches(&dirty, r)) {
                    step.apply(&mut out);
                }
            }
            Arc::new(out)
        };
        // Another photo's image shares nothing with this one.
        self.change = same_base.then(|| (Arc::downgrade(&previous), rects));
        self.base = Some(crate::develop::stage_cache::Same::of(base));
        self.ops = ops.retouch.to_vec();
        self.red_eye = ops.red_eye.to_vec();
        self.image = Some(image.clone());
        Ok(image)
    }
    /// `source` with Color and luminance noise reduction `d`, reused while neither changes; without
    /// one, `source` itself, and the last result is let go.
    #[cfg(test)]
    pub(crate) fn denoised(
        &mut self,
        source: &Arc<CameraImage>,
        d: Option<Denoise>,
        cancel: Cancel<'_>,
    ) -> Result<Arc<CameraImage>> {
        self.denoised_with(source, d, true, cancel, None)
    }
    /// Whether a CPU noise-reduced copy for `(source, d)` is already cached here.
    pub(crate) fn has_denoised(&self, source: &Arc<CameraImage>, d: &Denoise) -> bool {
        self.denoised
            .as_ref()
            .is_some_and(|(s, last, _)| s.is(source) && *last == *d)
    }
    /// Whether any CPU noise-reduced copy is cached here.
    #[cfg(test)]
    pub(crate) fn has_any_denoised(&self) -> bool {
        self.denoised.is_some()
    }
    /// Which noise-reduced image is cached here, by the order they were made: the
    /// same number is the same image. `None` without one.
    pub(crate) fn denoised_count(&self) -> Option<u64> {
        self.denoised.as_ref().map(|_| self.made)
    }
    /// `source` with Color and luminance noise reduction `d`, reused while neither changes;
    /// without one, `source` itself, and the last result is let go. When `backend`'s GPU
    /// already holds a GPU-only denoised buffer for `(source, d)`, reads it back instead
    /// of running noise reduction again (keeping the GPU buffer resident only when
    /// `keep_resident` is true and the resident path is active); otherwise runs on
    /// `backend`'s GPU when available and within device limits, falling back to CPU.
    pub(crate) fn denoised_with(
        &mut self,
        source: &Arc<CameraImage>,
        d: Option<Denoise>,
        keep_resident: bool,
        cancel: Cancel<'_>,
        mut backend: Option<&mut crate::develop::preview_renderer::Backend>,
    ) -> Result<Arc<CameraImage>> {
        let Some(d) = d else {
            self.denoised = None;
            return Ok(source.clone());
        };
        if let Some((s, last, out)) = &self.denoised
            && s.is(source)
            && *last == d
        {
            return Ok(out.clone());
        }
        // Free the previous result, and the retouched image built on it, before making
        // the next; spot removal is then rebuilt on the new one.
        self.denoised = None;
        self.base = None;
        self.image = None;
        self.change = None;
        if let Some(b) = backend.as_deref_mut() {
            let keep = keep_resident && b.resident_fallback.is_none();
            let retain = b.keep_denoised;
            if let Some(Some(out)) = b.run_pyramid(cancel, |gpu| {
                gpu.readback_denoised(source, &d, keep, retain, cancel)
            }) {
                self.denoised = Some((
                    crate::develop::stage_cache::Same::of(source),
                    d,
                    out.clone(),
                ));
                self.made += 1;
                return Ok(out);
            }
        }
        cancel.check("Render superseded")?;
        let out = d.apply_with(source, cancel, |base, chroma, chromatic, luminance| {
            let b = backend?;
            if !b.gpu.as_ref().is_some_and(|gpu| gpu.fits_pyramid(base)) {
                return None;
            }
            b.run_pyramid(cancel, |gpu| {
                gpu.denoise(base, chroma, chromatic, luminance, cancel)
            })
        })?;
        self.denoised = Some((
            crate::develop::stage_cache::Same::of(source),
            d,
            out.clone(),
        ));
        self.made += 1;
        Ok(out)
    }
    /// The last noise-reduced image, when the next [`Self::denoised_with`] of `source` with
    /// `d` will replace it rather than reuse it.
    pub(crate) fn replaced_by(
        &self,
        source: &Arc<CameraImage>,
        d: Option<&Denoise>,
    ) -> Option<Arc<CameraImage>> {
        let (s, last, out) = self.denoised.as_ref()?;
        (!(s.is(source) && Some(last) == d)).then(|| out.clone())
    }
    /// Whether `image` is the retouched image this cache holds.
    pub(crate) fn holds(&self, image: &crate::develop::stage_cache::ImageKey) -> bool {
        self.image.as_ref().is_some_and(|i| image.is_cpu(i))
    }
    /// Lets go of cached results whose source image is gone.
    pub(crate) fn forget_gone(&mut self) {
        use crate::develop::stage_cache::Keyed as _;
        if self.denoised.as_ref().is_some_and(|(s, ..)| s.gone()) {
            self.denoised = None;
        }
        if self.base.as_ref().is_some_and(|b| b.gone()) {
            self.base = None;
            self.image = None;
            self.change = None;
            self.ops.clear();
            self.red_eye.clear();
        }
    }
    /// Lets go of the noise-reduced image and everything built on it.
    pub(crate) fn forget_denoised(&mut self) {
        self.denoised = None;
        self.base = None;
        self.image = None;
        self.change = None;
    }
    /// Whether `image` is what the last change replaced; then the current image
    /// differs from it only in the returned rectangles.
    pub(crate) fn changed_from(
        &self,
        image: &crate::develop::stage_cache::ImageKey,
    ) -> Option<&[PixelRect]> {
        let (previous, rects) = self.change.as_ref()?;
        let ptr = image.cpu_ptr()?;
        std::ptr::eq(previous.as_ptr(), ptr).then_some(rects.as_slice())
    }
}
