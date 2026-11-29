//! The faces the People view and its tiles show: each cut out of its photo's embedded
//! preview, square around the face with room around it, on a thread of its own.
//!
//! Only the faces on screen are asked for (the view culls), the latest asked first,
//! so the faces scrolled to come before those scrolled past; a few hundred asks wait
//! at most, the oldest dropped. The cut-outs are kept as textures, at most [`KEPT`]
//! besides those drawn in this pass or the one before, the longest unused dropped
//! first.
use crate::catalog::FaceId;
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

/// The side of a cut-out face, in pixels: a tile's at twice its size.
const SIDE: u32 = 320;
/// The preview faces are cut from: as large as the scan's, so a small face stays sharp.
const EDGE: u32 = 1600;
/// How much of the cut-out the face's box takes, across.
const FACE_SHARE: f32 = 0.55;
/// Cut-outs kept besides those on screen (drawn in this pass or the one before): each
/// is 320 x 320 RGBA, 400 KiB, so about 100 MiB on top of what is on screen.
const KEPT: usize = 256;
/// Asks waiting at most; the oldest is dropped (and asked again once shown again).
const WAITING: usize = 256;

/// Cuts the face at a box (fractions of the upright image) out of a file's preview.
type Cut = fn(&Path, [f32; 4]) -> Option<egui::ColorImage>;

/// A face to cut out: its photo's file and its box (fractions of the upright image).
struct Job {
    face: FaceId,
    path: PathBuf,
    bbox: [f32; 4],
}

/// The asks waiting, the latest last, and whether the thread is to end.
#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    closed: bool,
}

/// A cut-out, and the pass it was last drawn in.
struct Kept {
    texture: egui::TextureHandle,
    used: u64,
}

/// The cut-out faces, and those asked for.
pub(super) struct Crops {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    rx: Receiver<(FaceId, Option<egui::ColorImage>)>,
    thread: Option<std::thread::JoinHandle<()>>,
    textures: HashMap<FaceId, Kept>,
    /// Asked for and not back yet.
    asked: HashSet<FaceId>,
    /// Faces that couldn't be cut out: not asked for again until [`Crops::retry`].
    failed: HashSet<FaceId>,
    /// Every face asked for, in order, for the tests.
    #[cfg(test)]
    pub(super) requested: Vec<FaceId>,
}

impl Crops {
    pub(super) fn start(wake: crate::catalog_session::Wake) -> Self {
        Self::with(wake, cut)
    }

    fn with(wake: crate::catalog_session::Wake, cut: Cut) -> Self {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        let (done, rx) = channel();
        let shared = queue.clone();
        let thread = std::thread::Builder::new()
            .name("face-crops".into())
            .spawn(move || {
                let (lock, ready) = &*shared;
                loop {
                    let job = {
                        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if queue.closed {
                                return;
                            }
                            if let Some(job) = queue.jobs.pop() {
                                break job;
                            }
                            queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let image = std::panic::catch_unwind(|| cut(&job.path, job.bbox))
                        .ok()
                        .flatten();
                    if done.send((job.face, image)).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .ok();
        Self {
            queue,
            rx,
            thread,
            textures: HashMap::new(),
            asked: HashSet::new(),
            failed: HashSet::new(),
            #[cfg(test)]
            requested: Vec::new(),
        }
    }

    /// The cut-out of `face`, asked for when it isn't there yet.
    pub(super) fn get(
        &mut self,
        ctx: &egui::Context,
        face: FaceId,
        path: &Path,
        bbox: [f32; 4],
    ) -> Option<&egui::TextureHandle> {
        let pass = ctx.cumulative_pass_nr();
        while let Ok((done, image)) = self.rx.try_recv() {
            self.asked.remove(&done);
            match image {
                Some(image) => {
                    let texture = ctx.load_texture(
                        format!("face-{}", done.0),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    // Asked for to be drawn: counted as drawn now, so it isn't
                    // dropped before it is.
                    self.textures.insert(
                        done,
                        Kept {
                            texture,
                            used: pass,
                        },
                    );
                }
                None => {
                    self.failed.insert(done);
                }
            }
        }
        self.forget_unused(pass);
        if !self.textures.contains_key(&face)
            && !self.failed.contains(&face)
            && self.asked.insert(face)
        {
            #[cfg(test)]
            self.requested.push(face);
            let (lock, ready) = &*self.queue;
            let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
            queue.jobs.push(Job {
                face,
                path: path.to_path_buf(),
                bbox,
            });
            if queue.jobs.len() > WAITING {
                let dropped = queue.jobs.remove(0);
                self.asked.remove(&dropped.face);
            }
            ready.notify_one();
        }
        let kept = self.textures.get_mut(&face)?;
        kept.used = pass;
        Some(&kept.texture)
    }

    /// Drops the cut-outs not drawn longest, while more than [`KEPT`] are kept,
    /// never one drawn in pass `pass` or the one before. This runs on a pass's first
    /// [`Crops::get`], before the faces on screen are drawn in it, so they are known
    /// by the previous pass.
    fn forget_unused(&mut self, pass: u64) {
        let over = self.textures.len().saturating_sub(KEPT);
        if over == 0 {
            return;
        }
        let mut unused: Vec<(u64, FaceId)> = self
            .textures
            .iter()
            .filter(|(_, k)| k.used + 1 < pass)
            .map(|(f, k)| (k.used, *f))
            .collect();
        unused.sort_unstable();
        for (_, face) in unused.into_iter().take(over) {
            self.textures.remove(&face);
        }
    }

    /// Faces that couldn't be cut out are tried again, once more photos are online.
    pub(super) fn retry(&mut self) {
        self.failed.clear();
    }

    /// Lets the thread go: it drops the faces still asked for and ends after the one
    /// it is on. Its handle, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.close();
        self.thread.take()
    }

    fn close(&self) {
        let (lock, ready) = &*self.queue;
        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
        queue.closed = true;
        queue.jobs.clear();
        ready.notify_all();
    }
}

/// Let go of without [`Crops::stop`] (its Library dropped), the thread drops the faces
/// still asked for as well.
impl Drop for Crops {
    fn drop(&mut self) {
        self.close();
    }
}

/// The face at `bbox` in the preview of the file at `path`, square, `SIDE` pixels.
fn cut(path: &Path, bbox: [f32; 4]) -> Option<egui::ColorImage> {
    let image = crate::app::library::thumbnail_of(path, EDGE).ok()?;
    let (w, h) = (image.width() as f32, image.height() as f32);
    let [x, y, bw, bh] = bbox;
    let side = ((bw * w).max(bh * h) / FACE_SHARE).min(w.min(h)).max(1.0);
    let cx = (x + bw / 2.0) * w;
    let cy = (y + bh / 2.0) * h;
    let left = (cx - side / 2.0).clamp(0.0, w - side) as u32;
    let top = (cy - side / 2.0).clamp(0.0, h - side) as u32;
    let crop = image::imageops::crop_imm(&image, left, top, side as u32, side as u32).to_image();
    let small = image::imageops::resize(&crop, SIDE, SIDE, image::imageops::FilterType::Triangle);
    Some(egui::ColorImage::from_rgb(
        [SIDE as usize, SIDE as usize],
        small.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-pixel cut-out of any face, or none for a file named "broken".
    fn dot(path: &Path, _: [f32; 4]) -> Option<egui::ColorImage> {
        (path.file_name()? != "broken")
            .then(|| egui::ColorImage::new([1, 1], vec![egui::Color32::WHITE]))
    }

    /// Asks for `faces`' cut-outs, pass after pass, until each is there; the
    /// textures kept after.
    fn cut_out(crops: &mut Crops, ctx: &egui::Context, faces: &[i64]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            ctx.run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
            let mut missing = false;
            for f in faces {
                missing |= crops
                    .get(ctx, FaceId(*f), Path::new("face.jpg"), [0.; 4])
                    .is_none();
            }
            if !missing {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "never cut out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// However many faces were shown, at most [`KEPT`] cut-outs are kept besides
    /// those drawn in this pass or the one before, the longest unused dropped first; one dropped is cut
    /// out again when shown again.
    #[test]
    fn cut_outs_not_drawn_for_longest_are_dropped() {
        let ctx = egui::Context::default();
        let mut crops = Crops::with(Arc::new(|| {}), dot);
        let first: Vec<i64> = (0..KEPT as i64).collect();
        let next: Vec<i64> = (KEPT as i64..KEPT as i64 + 100).collect();
        cut_out(&mut crops, &ctx, &first);
        cut_out(&mut crops, &ctx, &next);
        // A pass later, the first 100 are the ones gone.
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        crops.get(&ctx, FaceId(next[0]), Path::new("face.jpg"), [0.; 4]);
        assert_eq!(crops.textures.len(), KEPT);
        assert!((0..100).all(|f| !crops.textures.contains_key(&FaceId(f))));
        assert!(crops.textures.contains_key(&FaceId(100)));
        cut_out(&mut crops, &ctx, &[0]);
    }

    /// More faces on screen than [`KEPT`] (a person's page on a large display) are
    /// cut out once and stay, rather than being dropped and cut out again pass after
    /// pass. Review round 1, app finding 1.
    #[test]
    fn more_faces_on_screen_than_kept_stay_cut_out() {
        let ctx = egui::Context::default();
        let mut crops = Crops::with(Arc::new(|| {}), dot);
        let shown: Vec<i64> = (0..KEPT as i64 + 44).collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            ctx.run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
            let mut missing = 0;
            for f in &shown {
                if crops
                    .get(&ctx, FaceId(*f), Path::new("face.jpg"), [0.; 4])
                    .is_none()
                {
                    missing += 1;
                }
            }
            if missing == 0 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{missing} faces on screen never all cut out: {} asks for {} faces",
                crops.requested.len(),
                shown.len()
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // Asked for more than once before: the oldest of more than WAITING asks are
        // dropped, and asked for again.
        let asked = crops.requested.len();
        for _ in 0..5 {
            ctx.run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
            for f in &shown {
                assert!(
                    crops
                        .get(&ctx, FaceId(*f), Path::new("face.jpg"), [0.; 4])
                        .is_some()
                );
            }
        }
        assert_eq!(crops.requested.len(), asked, "a face was cut out again");
    }

    /// A face that couldn't be cut out isn't asked for again on every frame, only
    /// once told to try again.
    #[test]
    fn a_face_that_failed_is_tried_again_only_when_told() {
        let ctx = egui::Context::default();
        let mut crops = Crops::with(Arc::new(|| {}), dot);
        let broken = Path::new("broken");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !crops.failed.contains(&FaceId(1)) {
            crops.get(&ctx, FaceId(1), broken, [0.; 4]);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        crops.get(&ctx, FaceId(1), broken, [0.; 4]);
        assert_eq!(crops.requested, [FaceId(1)]);
        crops.retry();
        crops.get(&ctx, FaceId(1), broken, [0.; 4]);
        assert_eq!(crops.requested, [FaceId(1), FaceId(1)]);
    }

    /// Stopped, the thread ends without being given anything more.
    #[test]
    fn a_stopped_thread_ends() {
        let crops = Crops::with(Arc::new(|| {}), dot);
        crops.stop().unwrap().join().unwrap();
    }
}
