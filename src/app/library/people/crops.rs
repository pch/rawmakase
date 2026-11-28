//! The faces the People view and its tiles show: each cut out of its photo's embedded
//! preview, square around the face with room around it, on a thread of its own, and
//! kept as textures while the catalog is open.
use crate::catalog::FaceId;
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

/// The side of a cut-out face, in pixels: a tile's at twice its size.
const SIDE: u32 = 320;
/// The preview faces are cut from: as large as the scan's, so a small face stays sharp.
const EDGE: u32 = 1600;
/// How much of the cut-out the face's box takes, across.
const FACE_SHARE: f32 = 0.55;

/// A face to cut out: its photo's file and its box (fractions of the upright image).
struct Job {
    face: FaceId,
    path: PathBuf,
    bbox: [f32; 4],
}

/// The cut-out faces, and those asked for.
pub(super) struct Crops {
    tx: Option<Sender<Job>>,
    rx: Receiver<(FaceId, Option<egui::ColorImage>)>,
    thread: Option<std::thread::JoinHandle<()>>,
    textures: HashMap<FaceId, egui::TextureHandle>,
    asked: HashSet<FaceId>,
    /// Raised at exit: faces still asked for are dropped.
    closing: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Crops {
    pub(super) fn start(wake: crate::catalog_session::Wake) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed = closing.clone();
        let thread = std::thread::Builder::new()
            .name("face-crops".into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    if closed.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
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
            tx: Some(tx),
            rx,
            thread,
            textures: HashMap::new(),
            asked: HashSet::new(),
            closing,
        }
    }

    /// The cut-out of `face`, asked for when it isn't there yet.
    pub(super) fn get(
        &mut self,
        ctx: &egui::Context,
        face: FaceId,
        path: &std::path::Path,
        bbox: [f32; 4],
    ) -> Option<&egui::TextureHandle> {
        while let Ok((done, image)) = self.rx.try_recv() {
            if let Some(image) = image {
                let texture = ctx.load_texture(
                    format!("face-{}", done.0),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                self.textures.insert(done, texture);
            }
        }
        if !self.textures.contains_key(&face)
            && self.asked.insert(face)
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(Job {
                face,
                path: path.to_path_buf(),
                bbox,
            });
        }
        self.textures.get(&face)
    }

    /// Lets the thread go: it drops the faces still asked for and ends after the one
    /// it is on. Its handle, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.closing
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.tx = None;
        self.thread.take()
    }
}

/// Let go of without [`Crops::stop`] (its Library dropped), the thread drops the faces
/// still asked for as well.
impl Drop for Crops {
    fn drop(&mut self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The face at `bbox` in the preview of the file at `path`, square, `SIDE` pixels.
fn cut(path: &std::path::Path, bbox: [f32; 4]) -> Option<egui::ColorImage> {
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
