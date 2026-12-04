//! Merge to Panorama… in the app: its window, the solve it shows while it
//! is open, the stitch on a thread of its own, and the DNG added to the
//! catalog, stacked and shown.
//!
//! The Library's thumbnail menu, Photo › Photo Merge › Panorama… and the
//! `merge_panorama` command ask for it with the selection, which its window
//! puts in the order the photos were taken (the solve matches each photo
//! with the ones after it) and checks against the catalog (two photos or
//! more, each file once, one camera). The window starts solving at once, on
//! a thread of its own, and draws the solve when it is done: a picture
//! stitched from the places' thumbnails on another thread (each place's
//! frame outlined until then, or where there are none), Auto Crop, the field
//! and the canvas. Projection changes
//! only the canvas, so it redraws at once; Merge exposures (HDR), offered when the
//! solve found places with more than one exposure, solves again, since an
//! HDR place is solved with the photo its bracket is aligned to. Merge waits
//! for the solve the window shows.
//!
//! Merge saves the open edit, then captures everything the stitch reads
//! once: the photos' files as the solve read them, the solve itself, the
//! active photo's edit as the catalog has it, the options and the raw
//! defaults. The work is [`crate::merge_pano`]'s, as `rawmakase merge-pano`
//! does it: the DNG is published beside the first photo, or nothing is.
//! From there it is Merge to HDR's lifecycle: progress and Cancel in the top
//! bar, the DNG added on a worker of its own under the catalog's
//! folder-change activity, then stacked and shown.
//!
//! Closing the window cancels its solve. A [`task::Task`]'s generation
//! rejects every result but the latest solve's and the running stitch's, and
//! every ending, a panic included, clears what was running and the
//! folder-change activity.
use crate::app::{Editor, Module, task, worker::Event};
use crate::camera_data::Demosaic;
use crate::catalog::{CatalogLocation, PhotoId};
use crate::edits::EditRecord;
use crate::merge_hdr::{ActiveEdit, Published};
use crate::merge_pano::Solved;
use crate::raw_defaults::DevelopDefaults;
use anyhow::{Context, Result};
use eframe::egui;
use rawmakase_cancel::Cancel;
use rawmakase_pano::{Options, Picture, Projection, Solution, Stage, StitchStage, Thumbnail};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The long edge of the window's picture of the solve, in pixels: the
/// drawing's width on a 2× display, about.
const PICTURE_EDGE: u32 = 1200;

/// The thumbnails the picture is stitched from, within this many pixels:
/// the Library's own, which its cache keeps.
const THUMBNAIL_EDGE: u32 = 640;

/// What the close guard calls a stitch.
pub(in crate::app) const MERGE_PANO: &str = "Merge to Panorama";

/// Merge to Panorama's window, its solve, its stitch and the DNG on its way
/// into the catalog.
#[derive(Default)]
pub(in crate::app) struct MergePano {
    /// The stitch.
    task: task::Task,
    /// The window's solve.
    solving: task::Task,
    /// The window's picture, stitched from the thumbnails.
    drawing: task::Task,
    dialog: Option<Dialog>,
    running: Option<Running>,
    /// The stitch's thread and the solves' (a solve replaced is cancelled
    /// and ends on its own), for quitting to wait for.
    thread: Option<std::thread::JoinHandle<()>>,
    solve_threads: Vec<std::thread::JoinHandle<()>>,
    /// The pictures' threads, as the solves'.
    draw_threads: Vec<std::thread::JoinHandle<()>>,
    /// Stand in for the solve and the stitch, for a test.
    #[cfg(test)]
    pub(in crate::app) solve_stub: Option<SolveStub>,
    #[cfg(test)]
    pub(in crate::app) stub: Option<Stub>,
    #[cfg(test)]
    pub(in crate::app) thumbnail_stub: Option<ThumbnailStub>,
}

/// A test's solve, given the photos, the options and the cancel.
#[cfg(test)]
pub(in crate::app) type SolveStub =
    Arc<dyn Fn(&[PathBuf], &Options, Cancel<'_>) -> Result<Solved> + Send + Sync>;
/// A test's thumbnail of a photo, standing in for the cache and the file's.
#[cfg(test)]
pub(in crate::app) type ThumbnailStub = Arc<dyn Fn(&Path) -> Option<image::RgbImage> + Send + Sync>;
/// A test's stitch: what it publishes, given the job and its cancel.
#[cfg(test)]
pub(in crate::app) type Stub = Arc<dyn Fn(&Job, Cancel<'_>) -> Result<Published> + Send + Sync>;

/// The window, while it is open.
struct Dialog {
    /// The catalog the photos are of: their ids name other photos in another.
    catalog: CatalogLocation,
    /// The photos, in the order they were taken.
    photos: Vec<PhotoId>,
    /// Their files, in that order.
    sources: Vec<PathBuf>,
    /// The one the panorama's edit starts from, Lightroom's active photo.
    active: PhotoId,
    /// Why these photos can't be merged, as far as the catalog tells.
    problem: Option<String>,
    solve: Solve,
    projection: Option<Projection>,
    hdr: bool,
    /// What the last solve that finished found of brackets
    /// ([`brackets`]): Merge exposures (HDR) is offered while it found some,
    /// or while HDR is on, so it can always be turned off again.
    brackets: Option<String>,
    auto_crop: bool,
    stack: bool,
    open: bool,
}

/// The window's solve.
enum Solve {
    Solving {
        generation: u64,
        /// Asked for with HDR on.
        hdr: bool,
        /// The demosaic it decodes with.
        demosaic: Demosaic,
        progress: Arc<Mutex<Option<Stage>>>,
    },
    Done {
        /// Solved with HDR on.
        hdr: bool,
        /// The demosaic it decoded with, which the stitch decodes with too.
        demosaic: Demosaic,
        solved: Box<Solved>,
        /// Each place's thumbnail ([`thumbnails`]), which the picture is
        /// stitched from.
        frames: Arc<Vec<Option<Thumbnail>>>,
        /// The solve in the window's projection, or why it can't be shown in
        /// it.
        shown: Result<Box<Shown>, String>,
        /// The projection [`Self::Done::shown`] is in.
        projection: Option<Projection>,
    },
    Failed(String),
}

/// A solve in the window's projection, with what is drawn of it, worked
/// out once rather than every frame.
struct Shown {
    solution: Solution,
    /// Each place's frame on the canvas ([`Solution::outlines`]).
    outlines: Vec<Vec<[f64; 2]>>,
    /// Auto Crop as the outlines tell it ([`Solution::crop_estimate`]).
    crop: Option<[f32; 4]>,
    /// The panorama stitched from the thumbnails ([`Solution::picture`]),
    /// `None` until it is or when there are no thumbnails, and its texture
    /// once drawn.
    picture: Option<Picture>,
    texture: Option<egui::TextureHandle>,
}

impl Shown {
    /// `solution` in `projection`, or why it can't be shown or stitched in
    /// it. Its picture comes later, from a thread of its own
    /// ([`Editor::draw_pano`]).
    fn of(solution: &Solution, projection: Option<Projection>) -> Result<Box<Self>, String> {
        let solution = solution
            .reprojected(projection)
            .map_err(|e| e.to_string())?;
        solution.fits().map_err(|e| e.to_string())?;
        Ok(Box::new(Self {
            outlines: solution.outlines(),
            crop: solution.crop_estimate(),
            picture: None,
            texture: None,
            solution,
        }))
    }

    /// The picture's texture, loaded on the first frame that draws it.
    fn texture(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if self.texture.is_none()
            && let Some(p) = &self.picture
        {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [p.width as usize, p.height as usize],
                p.pixels.as_flattened(),
            );
            self.texture =
                Some(ctx.load_texture("merge-pano-picture", image, egui::TextureOptions::LINEAR));
        }
        self.texture.as_ref()
    }
}

/// What a stitch reads, captured once when it starts.
pub(in crate::app) struct Job {
    /// The photos' files, in the order they were taken.
    pub(in crate::app) sources: Vec<PathBuf>,
    /// The active photo's place in [`Self::sources`].
    pub(in crate::app) active: usize,
    /// The photos as the solve read them, and its solution in the window's
    /// projection.
    solved: Solved,
    options: Options,
    /// The active photo's edit as the catalog had it.
    record: EditRecord,
    auto_crop: bool,
    raw_defaults: Arc<DevelopDefaults>,
    libraries: crate::libraries::Libraries,
    gpu: Option<crate::develop::gpu::Options>,
}

/// A stitch under way, from Merge until its DNG is in the catalog.
struct Running {
    generation: u64,
    catalog: CatalogLocation,
    /// The photos stitched, to stack the DNG with.
    photos: Vec<PhotoId>,
    places: usize,
    stack: bool,
    open: bool,
    progress: Arc<Mutex<Progress>>,
    phase: Phase,
}

#[derive(Clone, Copy, Default)]
enum Progress {
    #[default]
    Starting,
    Stage(StitchStage),
}

enum Phase {
    Stitching,
    /// Published, waiting for the catalog's folder-change activity.
    Waiting(Published),
    /// Its import worker is adding it.
    Adding(Published),
}

/// What the window's solve found: the solve, and each place's thumbnail.
pub(crate) struct Found {
    solved: Solved,
    frames: Vec<Option<Thumbnail>>,
}

/// What the solve's, the stitch's and the import's workers send back.
pub(crate) enum Done {
    Solved {
        generation: u64,
        result: Result<Box<Found>, String>,
    },
    Merged {
        generation: u64,
        result: Result<Box<Published>, String>,
        cancelled: bool,
    },
    Added {
        generation: u64,
        /// False when the catalog had the DNG already.
        result: Result<bool, String>,
    },
    Drawn {
        generation: u64,
        /// The canvas it was stitched for.
        projection: Projection,
        canvas: [u64; 2],
        picture: Option<Box<Picture>>,
    },
}

impl MergePano {
    pub(in crate::app) fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }
    /// The photos the open window would stitch, in its order.
    #[cfg(test)]
    pub(in crate::app) fn dialog_photos(&self) -> Option<&[PhotoId]> {
        self.dialog.as_ref().map(|d| d.photos.as_slice())
    }
    /// Whether the open window's solve is done and Merge can start.
    #[cfg(test)]
    pub(in crate::app) fn can_merge(&self) -> bool {
        self.dialog.as_ref().is_some_and(Dialog::can_merge)
    }
    /// A stitch is under way, or its DNG waits to be added: closing waits for
    /// it. Once its import has begun, the folder change it holds is what
    /// closing waits for.
    pub(in crate::app) fn running(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| !matches!(r.phase, Phase::Adding(_)))
    }
    /// Closes the window and stops its solve.
    pub(in crate::app) fn close_dialog(&mut self) {
        self.dialog = None;
        self.solving.invalidate();
        self.drawing.invalidate();
    }
    /// Stops the stitch, or forgets a DNG waiting to be added; returns the
    /// DNG left outside the catalog, if one was published. A stitch stopped
    /// publishes nothing. An import under way is left to finish.
    pub(in crate::app) fn cancel(&mut self) -> Option<PathBuf> {
        if !self.running() {
            return None;
        }
        self.task.invalidate();
        match self.running.take()?.phase {
            Phase::Waiting(published) => Some(published.path),
            _ => None,
        }
    }
    /// Quitting's step: the window's solve and the stitch are cancelled and
    /// their threads handed over to wait for, under the exit's deadline.
    pub(in crate::app) fn stop(&mut self) -> Vec<task::Stopping> {
        self.close_dialog();
        self.cancel();
        std::iter::once(self.thread.take())
            .chain(self.solve_threads.drain(..).map(Some))
            .chain(self.draw_threads.drain(..).map(Some))
            .map(task::Stopping::new)
            .collect()
    }
}

impl Dialog {
    fn solution(&self) -> Option<&Solution> {
        match &self.solve {
            Solve::Done { shown: Ok(s), .. } => Some(&s.solution),
            _ => None,
        }
    }
    /// The solve shown is the one the options ask for, and nothing stands in
    /// the way.
    fn can_merge(&self) -> bool {
        self.problem.is_none()
            && matches!(&self.solve, Solve::Done { hdr, shown: Ok(_), .. } if *hdr == self.hdr)
    }
}

impl Editor {
    /// Opens Merge to Panorama's window for `ids`, the Library's selection,
    /// and starts solving.
    pub(in crate::app) fn open_merge_pano(&mut self, ids: Vec<PhotoId>) {
        if self.merge_pano.running.is_some() {
            self.core
                .messages
                .warn("A panorama is already being stitched: wait for it, or cancel it, first.");
            return;
        }
        if self
            .merge_pano
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            self.core
                .messages
                .warn("The panorama cancelled is still stopping: try again in a moment.");
            return;
        }
        let Some(library) = &self.library else {
            return;
        };
        let mut photos: Vec<_> = ids.iter().filter_map(|id| library.photo(*id)).collect();
        // The order they were taken in, which the solve matches neighbours by.
        photos.sort_by(|a, b| {
            (a.captured.as_str(), a.filename.as_str())
                .cmp(&(b.captured.as_str(), b.filename.as_str()))
        });
        let ids: Vec<PhotoId> = photos.iter().map(|p| p.id).collect();
        let active = library
            .selected()
            .filter(|id| ids.contains(id))
            .or(ids.first().copied());
        let Some(active) = active else {
            return;
        };
        let catalog = library.session.catalog();
        let cameras: Vec<Option<String>> = ids
            .iter()
            .map(|id| {
                catalog
                    .photo_info(*id)
                    .ok()
                    .flatten()
                    .and_then(|i| i.camera)
            })
            .collect();
        let problem = problem(
            &photos
                .iter()
                .map(|p| (p.filename.as_str(), p.path.as_path()))
                .collect::<Vec<_>>(),
            &cameras,
        );
        let sources = photos.iter().map(|p| p.path.clone()).collect();
        let location = catalog.location().clone();
        self.merge_pano.dialog = Some(Dialog {
            catalog: location,
            photos: ids,
            sources,
            active,
            solve: Solve::Failed(String::new()),
            problem,
            projection: None,
            hdr: false,
            brackets: None,
            auto_crop: true,
            stack: false,
            open: true,
        });
        self.solve_pano();
    }

    /// Solves the open window's photos with its HDR choice, replacing any
    /// solve still running.
    fn solve_pano(&mut self) {
        let Some(dialog) = &mut self.merge_pano.dialog else {
            return;
        };
        if dialog.problem.is_some() {
            dialog.solve = Solve::Failed(String::new());
            return;
        }
        let (generation, cancel) = self.merge_pano.solving.start();
        // The picture of the solve this one replaces is no longer wanted.
        self.merge_pano.drawing.invalidate();
        let progress = Arc::new(Mutex::new(None));
        let demosaic = self.session.demosaic;
        dialog.solve = Solve::Solving {
            generation,
            hdr: dialog.hdr,
            demosaic,
            progress: progress.clone(),
        };
        let sources = dialog.sources.clone();
        let options = Options {
            demosaic,
            projection: None,
            hdr: dialog.hdr,
        };
        #[cfg(test)]
        let stub = self.merge_pano.solve_stub.clone();
        #[cfg(test)]
        let thumbnail_stub = self.merge_pano.thumbnail_stub.clone();
        let thread = task::spawn_joinable(
            self.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let cancel_now = Cancel::new(&cancel);
                let set = |stage| *progress.lock().unwrap_or_else(|e| e.into_inner()) = Some(stage);
                #[cfg(test)]
                let result = match stub {
                    Some(stub) => stub(&sources, &options, cancel_now),
                    None => crate::merge_pano::solve(&sources, &options, &set, cancel_now),
                };
                #[cfg(not(test))]
                let result = crate::merge_pano::solve(&sources, &options, &set, cancel_now);
                let result = result.map(|solved| {
                    // A test reads its stub's thumbnails, never the cache.
                    #[cfg(test)]
                    let frames = thumbnails(
                        &solved.solution,
                        &sources,
                        &mut |_| None,
                        &|path| thumbnail_stub.as_ref().and_then(|stub| stub(path)),
                        cancel_now,
                    );
                    #[cfg(not(test))]
                    let frames = {
                        let cache = crate::catalog_environment::previews().open().ok();
                        thumbnails(
                            &solved.solution,
                            &sources,
                            &mut |path| cache.as_ref()?.load(path).ok().flatten(),
                            &|path| crate::app::library::thumbnail_of(path, THUMBNAIL_EDGE).ok(),
                            cancel_now,
                        )
                    };
                    Box::new(Found { solved, frames })
                });
                let _ = tx.send(Event::MergePano(Box::new(Done::Solved {
                    generation,
                    result: result.map_err(|e| format!("{e:#}")),
                })));
            },
            move |tx, why| {
                let _ = tx.send(Event::MergePano(Box::new(Done::Solved {
                    generation,
                    result: Err(why),
                })));
            },
        );
        // A solve replaced is cancelled; its thread ends on its own.
        let threads = &mut self.merge_pano.solve_threads;
        threads.retain(|t| !t.is_finished());
        threads.push(thread);
    }

    /// Merge to Panorama's window: the solve drawn, the options, Cancel and
    /// Merge.
    pub(in crate::app) fn merge_pano_window(&mut self, ctx: &egui::Context) {
        use crate::app::ui::design::{self, Tone, button, inset, space, text};
        use crate::app::ui::widgets;
        let Some(mut dialog) = self.merge_pano.dialog.take() else {
            return;
        };
        let palette = crate::app::ui::theme::palette(ctx);
        let mut merge = false;
        let mut cancel = false;
        let hdr_before = dialog.hdr;
        if let Solve::Done {
            shown: Ok(shown), ..
        } = &mut dialog.solve
        {
            shown.texture(ctx);
        }
        let response = egui::Modal::new(egui::Id::new("merge-pano"))
            .frame(widgets::modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                widgets::name_dialog(ui, "Merge to Panorama");
                ui.set_width(560.);
                ui.label(
                    egui::RichText::new("Merge to Panorama")
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::M);
                preview(ui, &dialog, &palette);
                if let Some(s) = dialog.solution() {
                    ui.add_space(space::S);
                    ui.label(
                        egui::RichText::new(summary(s, dialog.photos.len()))
                            .size(text::LABEL)
                            .color(palette.tone(Tone::MUTED)),
                    );
                }
                ui.add_space(space::M);
                widgets::dropdown_row(ui, |ui| {
                    ui.label("Projection");
                    let auto = match dialog.solution() {
                        Some(s) if dialog.projection.is_none() => {
                            format!("Auto ({})", projection_name(s.projection))
                        }
                        _ => "Auto".to_owned(),
                    };
                    let selected = dialog
                        .projection
                        .map_or(auto.clone(), |p| projection_name(p).to_owned());
                    widgets::named_menu(
                        widgets::dropdown(ui, "merge-pano-projection")
                            .width(190.)
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut dialog.projection, None, auto);
                                for p in [
                                    Projection::Spherical,
                                    Projection::Cylindrical,
                                    Projection::Perspective,
                                ] {
                                    ui.selectable_value(
                                        &mut dialog.projection,
                                        Some(p),
                                        projection_name(p),
                                    );
                                }
                            }),
                        "Projection",
                    );
                });
                if dialog.brackets.is_some() || dialog.hdr {
                    let brackets = dialog.brackets.clone().unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut dialog.hdr, "Merge exposures (HDR)");
                        ui.label(
                            egui::RichText::new(brackets)
                                .size(text::LABEL)
                                .color(palette.tone(Tone::MUTED)),
                        );
                    });
                }
                ui.checkbox(&mut dialog.auto_crop, "Auto Crop");
                ui.checkbox(&mut dialog.stack, "Create Stack");
                ui.checkbox(&mut dialog.open, "Open after Merge");
                ui.add_space(space::S);
                ui.label(
                    egui::RichText::new(
                        "The panorama is saved as a DNG beside the first photo, named after it, \
                         and starts with the active photo's white balance and profile.",
                    )
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
                );
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    merge = ui
                        .add_enabled_ui(dialog.can_merge(), |ui| {
                            widgets::primary_button(ui, "Merge")
                        })
                        .inner
                        .clicked();
                });
            });
        if cancel || response.should_close() {
            self.merge_pano.close_dialog();
            return;
        }
        let redraw = reproject(&mut dialog);
        let resolve = dialog.hdr != hdr_before;
        if merge {
            self.merge_pano.dialog = None;
            self.start_merge_pano(dialog);
            return;
        }
        if matches!(dialog.solve, Solve::Solving { .. }) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        self.merge_pano.dialog = Some(dialog);
        if resolve {
            self.solve_pano();
        } else if redraw {
            self.draw_pano();
        }
    }

    /// Starts stitching what `dialog` shows, once the open edit is saved:
    /// the active photo's edit is read from the catalog. When the edit can't
    /// be saved or read, the window stays open with its solve, so Merge can
    /// be tried again without solving again.
    fn start_merge_pano(&mut self, dialog: Dialog) {
        if !self.flush() {
            self.core
                .messages
                .warn("Merge to Panorama didn't start: the open edit couldn't be saved first.");
            self.merge_pano.dialog = Some(dialog);
            return;
        }
        let Some(library) = &self.library else {
            return;
        };
        if *library.session.catalog().location() != dialog.catalog {
            self.core.messages.warn(
                "Merge to Panorama didn't start: another catalog is open now. Choose the photos \
                 again.",
            );
            return;
        }
        let gone = dialog
            .photos
            .iter()
            .zip(&dialog.sources)
            .any(|(id, path)| library.photo(*id).is_none_or(|p| p.path != *path));
        let active = dialog.photos.iter().position(|id| *id == dialog.active);
        let (Some(active), false) = (active, gone) else {
            self.core.messages.warn(
                "Merge to Panorama didn't start: its photos are no longer in the catalog as they \
                 were.",
            );
            return;
        };
        let record = match library.session.catalog().edit_record(dialog.active) {
            Ok(record) => record,
            Err(e) => {
                self.core.messages.fail(format!(
                    "Merge to Panorama didn't start: the active photo's edit couldn't be read: \
                     {e:#}"
                ));
                self.merge_pano.dialog = Some(dialog);
                return;
            }
        };
        // The window is gone from here on: neither its solve nor its picture
        // is wanted.
        self.merge_pano.solving.invalidate();
        self.merge_pano.drawing.invalidate();
        let Solve::Done {
            solved,
            demosaic,
            shown: Ok(shown),
            ..
        } = dialog.solve
        else {
            return;
        };
        let places = shown.solution.positions.len();
        let job = Job {
            active,
            solved: Solved {
                inputs: solved.inputs,
                solution: shown.solution,
            },
            options: Options {
                demosaic,
                projection: dialog.projection,
                hdr: dialog.hdr,
            },
            record,
            auto_crop: dialog.auto_crop,
            raw_defaults: self.core.raw_defaults().clone(),
            libraries: self.core.libraries.clone(),
            gpu: Some(crate::environment::gpu_options().clone()),
            sources: dialog.sources,
        };
        let (generation, cancel) = self.merge_pano.task.start();
        let progress = Arc::new(Mutex::new(Progress::default()));
        self.merge_pano.running = Some(Running {
            generation,
            catalog: dialog.catalog,
            photos: dialog.photos,
            places,
            stack: dialog.stack,
            open: dialog.open,
            progress: progress.clone(),
            phase: Phase::Stitching,
        });
        #[cfg(test)]
        let stub = self.merge_pano.stub.clone();
        let thread = task::spawn_joinable(
            self.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let cancel_now = Cancel::new(&cancel);
                let result = unchanged(&job.solved).and_then(|()| {
                    #[cfg(test)]
                    let result = match stub {
                        Some(stub) => stub(&job, cancel_now),
                        None => run(job, &progress, cancel_now),
                    };
                    #[cfg(not(test))]
                    let result = run(job, &progress, cancel_now);
                    result
                });
                let cancelled = result.as_ref().is_err_and(|e| {
                    matches!(
                        e.downcast_ref::<rawmakase_pano::Error>(),
                        Some(rawmakase_pano::Error::Cancelled)
                    ) || matches!(
                        e.downcast_ref::<rawmakase_hdr_merge::Error>(),
                        Some(rawmakase_hdr_merge::Error::Cancelled)
                    )
                });
                let _ = tx.send(Event::MergePano(Box::new(Done::Merged {
                    generation,
                    result: result.map(Box::new).map_err(|e| format!("{e:#}")),
                    cancelled,
                })));
            },
            move |tx, why| {
                let _ = tx.send(Event::MergePano(Box::new(Done::Merged {
                    generation,
                    result: Err(why),
                    cancelled: false,
                })));
            },
        );
        // The last stitch's thread had ended (`open_merge_pano`).
        self.merge_pano.thread = Some(thread);
    }

    /// The stitch's progress and Cancel in the top bar.
    pub(in crate::app) fn merge_pano_progress(&mut self, ui: &mut egui::Ui) {
        let Some(running) = &self.merge_pano.running else {
            return;
        };
        let (line, fraction) = match &running.phase {
            Phase::Stitching => match *running.progress.lock().unwrap_or_else(|e| e.into_inner()) {
                Progress::Starting => ("Panorama: starting".to_owned(), 0.),
                Progress::Stage(StitchStage::Solve(_)) => ("Panorama: solving".to_owned(), 0.),
                Progress::Stage(StitchStage::Decode(i)) => (
                    format!("Panorama: reading place {} of {}", i + 1, running.places),
                    0.3 * i as f32 / running.places.max(1) as f32,
                ),
                Progress::Stage(StitchStage::Render(done)) => (
                    format!("Panorama: stitching {}%", (done * 100.) as u32),
                    0.3 + 0.65 * done,
                ),
                Progress::Stage(StitchStage::Write) => ("Panorama: saving".to_owned(), 0.95),
            },
            Phase::Waiting(_) | Phase::Adding(_) => {
                ("Panorama: adding to the catalog".to_owned(), 1.)
            }
        };
        let stoppable = self.merge_pano.running();
        if crate::app::ui::widgets::bar_progress(
            ui,
            &line,
            fraction,
            stoppable.then_some(("cancel-merge-pano", "Stop stitching")),
        ) {
            self.cancel_merge_pano();
        }
    }

    /// Cancel in the top bar, or in the close guard: the stitch stops and
    /// publishes nothing; a DNG already saved stays outside the catalog.
    pub(in crate::app) fn cancel_merge_pano(&mut self) {
        let running = self.merge_pano.running();
        match self.merge_pano.cancel() {
            Some(path) => self.core.messages.warn(format!(
                "Merge to Panorama: saved at {}, not added to the catalog",
                path.display()
            )),
            None if running => self.core.messages.note("Merge to Panorama cancelled"),
            None => {}
        }
    }

    /// A worker of the window or the stitch reported back.
    pub(in crate::app) fn merge_pano_done(&mut self, done: Done) {
        match done {
            Done::Solved { generation, result } => self.pano_solved(generation, result),
            Done::Merged {
                generation,
                result,
                cancelled,
            } => self.pano_merged(generation, result, cancelled),
            Done::Added { generation, result } => self.pano_added(generation, result),
            Done::Drawn {
                generation,
                projection,
                canvas,
                picture,
            } => self.pano_drawn(generation, projection, canvas, picture),
        }
    }

    fn pano_solved(&mut self, generation: u64, result: Result<Box<Found>, String>) {
        if !self.merge_pano.solving.counts(generation) {
            return;
        }
        self.merge_pano.solving.finish(generation);
        let Some(dialog) = &mut self.merge_pano.dialog else {
            return;
        };
        let Solve::Solving {
            generation: g,
            hdr,
            demosaic,
            ..
        } = dialog.solve
        else {
            return;
        };
        if g != generation {
            return;
        }
        dialog.solve = match result {
            Ok(found) => {
                let Found { solved, frames } = *found;
                let shown = Shown::of(&solved.solution, dialog.projection);
                dialog.brackets = brackets(&solved.solution);
                Solve::Done {
                    hdr,
                    demosaic,
                    solved: Box::new(solved),
                    frames: Arc::new(frames),
                    shown,
                    projection: dialog.projection,
                }
            }
            Err(why) => Solve::Failed(why),
        };
        self.draw_pano();
    }

    /// Stitches the window's picture of the solve it shows, in its
    /// projection, on a thread of its own: the pixel work stays off the UI
    /// thread and the pool exports share. A picture asked for before
    /// replaces it.
    fn draw_pano(&mut self) {
        let Some(Dialog {
            solve:
                Solve::Done {
                    frames,
                    shown: Ok(shown),
                    ..
                },
            ..
        }) = &self.merge_pano.dialog
        else {
            return;
        };
        if frames.iter().all(Option::is_none) {
            return;
        }
        let (generation, cancel) = self.merge_pano.drawing.start();
        let frames = frames.clone();
        let solution = shown.solution.clone();
        let (projection, canvas) = (solution.projection, solution.canvas);
        let thread = task::spawn_joinable(
            self.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let picture = solution.picture(&frames, PICTURE_EDGE, Cancel::new(&cancel));
                let _ = tx.send(Event::MergePano(Box::new(Done::Drawn {
                    generation,
                    projection,
                    canvas,
                    picture: picture.map(Box::new),
                })));
            },
            move |tx, _| {
                let _ = tx.send(Event::MergePano(Box::new(Done::Drawn {
                    generation,
                    projection,
                    canvas,
                    picture: None,
                })));
            },
        );
        let threads = &mut self.merge_pano.draw_threads;
        threads.retain(|t| !t.is_finished());
        threads.push(thread);
    }

    fn pano_drawn(
        &mut self,
        generation: u64,
        projection: Projection,
        canvas: [u64; 2],
        picture: Option<Box<Picture>>,
    ) {
        if !self.merge_pano.drawing.counts(generation) {
            return;
        }
        self.merge_pano.drawing.finish(generation);
        if let Some(Dialog {
            solve: Solve::Done {
                shown: Ok(shown), ..
            },
            ..
        }) = &mut self.merge_pano.dialog
            && shown.solution.projection == projection
            && shown.solution.canvas == canvas
        {
            shown.picture = picture.map(|p| *p);
            shown.texture = None;
        }
    }

    fn pano_merged(
        &mut self,
        generation: u64,
        result: Result<Box<Published>, String>,
        cancelled: bool,
    ) {
        let current = self
            .merge_pano
            .running
            .as_ref()
            .is_some_and(|r| r.generation == generation && matches!(r.phase, Phase::Stitching));
        if !current {
            // Cancelled, but done just before it saw that.
            if let Ok(published) = result {
                self.core.messages.warn(format!(
                    "Merge to Panorama: saved at {}, not added to the catalog",
                    published.path.display()
                ));
            }
            return;
        }
        self.merge_pano.task.finish(generation);
        let published = match result {
            Ok(published) => *published,
            Err(why) => {
                self.merge_pano.running = None;
                if cancelled {
                    self.core.messages.note("Merge to Panorama cancelled");
                } else {
                    self.core.messages.fail(format!("Merge to Panorama: {why}"));
                }
                return;
            }
        };
        for note in &published.notes {
            self.core
                .messages
                .warn(format!("Merge to Panorama: {note}"));
        }
        if !self.stitching_into_open_catalog() {
            let name = self
                .merge_pano
                .running
                .take()
                .map(|r| r.catalog.name())
                .unwrap_or_default();
            self.core.messages.warn(format!(
                "Merge to Panorama: saved at {}, but not added to {name}: another catalog is \
                 open now",
                published.path.display()
            ));
            return;
        }
        let running = self.merge_pano.running.as_mut().expect("checked above");
        running.phase = Phase::Waiting(published);
        self.add_stitched();
    }

    /// Adds the DNG waiting to the catalog once nothing else holds it;
    /// called each frame meanwhile.
    pub(in crate::app) fn add_stitched(&mut self) {
        let waiting = self
            .merge_pano
            .running
            .as_ref()
            .is_some_and(|r| matches!(r.phase, Phase::Waiting(_)));
        if !waiting {
            return;
        }
        if !self.stitching_into_open_catalog() {
            if let Some(Phase::Waiting(published)) = self.merge_pano.running.take().map(|r| r.phase)
            {
                self.core.messages.warn(format!(
                    "Merge to Panorama: saved at {}, but not added: another catalog is open now",
                    published.path.display()
                ));
            }
            return;
        }
        // Excludes Add Folder, Synchronize, batch edits, file operations, a
        // source's report, Merge to HDR's import and a catalog change until
        // the worker reports back.
        if !self.core.activity.begin_folder_change() {
            return;
        }
        let running = self.merge_pano.running.as_mut().expect("checked above");
        let phase = std::mem::replace(&mut running.phase, Phase::Stitching);
        let Phase::Waiting(published) = phase else {
            unreachable!("checked above");
        };
        let generation = running.generation;
        let location = running.catalog.clone();
        let job = Published {
            path: published.path.clone(),
            recipe: published.recipe.clone(),
            notes: Vec::new(),
        };
        running.phase = Phase::Adding(published);
        task::spawn(
            self.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let result = crate::catalog_environment::catalogs()
                    .open(&location)
                    .with_context(|| {
                        format!(
                            "The panorama was saved at {}, but couldn't be added to the catalog",
                            job.path.display()
                        )
                    })
                    .and_then(|mut catalog| {
                        crate::merge_hdr::import(
                            &mut catalog,
                            &job,
                            &crate::catalog_session::new_photo_defaults(),
                        )
                    })
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(Event::MergePano(Box::new(Done::Added {
                    generation,
                    result,
                })));
            },
            move |tx, why| {
                let _ = tx.send(Event::MergePano(Box::new(Done::Added {
                    generation,
                    result: Err(why),
                })));
            },
        );
    }

    /// Whether the catalog the running stitch started in is still open.
    fn stitching_into_open_catalog(&self) -> bool {
        let open = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location());
        self.merge_pano
            .running
            .as_ref()
            .is_some_and(|r| open == Some(&r.catalog))
    }

    /// The DNG's import reported back: the catalog is free again, and the
    /// Library shows the panorama, stacked as asked.
    fn pano_added(&mut self, generation: u64, result: Result<bool, String>) {
        let ours = self
            .merge_pano
            .running
            .as_ref()
            .is_some_and(|r| r.generation == generation && matches!(r.phase, Phase::Adding(_)));
        if !ours {
            return;
        }
        self.core.activity.finish_dialog();
        let running = self.merge_pano.running.take().expect("checked above");
        let Phase::Adding(published) = running.phase else {
            unreachable!("checked above");
        };
        let path = published.path;
        let added = match result {
            Ok(added) => added,
            Err(why) => {
                self.core.messages.fail(format!("Merge to Panorama: {why}"));
                return;
            }
        };
        let same = self
            .library
            .as_ref()
            .is_some_and(|l| *l.session.catalog().location() == running.catalog);
        if !same {
            self.core.messages.warn(format!(
                "Merge to Panorama: {} was added to {}, which is no longer open",
                path.display(),
                running.catalog.name()
            ));
            return;
        }
        if added
            && self.commit_library_drafts()
            && let Some(library) = &mut self.library
        {
            match library.reread_after_added() {
                Ok(()) => library.start_background_reads(),
                Err(e) => self.core.messages.fail(format!(
                    "Merge to Panorama: added, but the catalog could not be read again: {e:#}"
                )),
            }
        }
        let Some(photo) = self.catalog_photo_at(&path) else {
            self.core.messages.warn(format!(
                "Merge to Panorama: {} added, but not stacked or shown: it shows once the \
                 catalog is read again",
                file_name(&path)
            ));
            return;
        };
        if running.stack
            && let Some(library) = &mut self.library
        {
            match library.stack_merge(
                photo,
                running.photos,
                "Stacked the panorama with its photos",
            ) {
                Ok(true) => {}
                Ok(false) => self.core.messages.warn(format!(
                    "Merge to Panorama: {} wasn't stacked: none of its photos is in its folder",
                    file_name(&path)
                )),
                Err(e) => self.core.messages.fail(format!(
                    "Merge to Panorama: {} added, but not stacked: {e:#}",
                    file_name(&path)
                )),
            }
            self.core.messages.absorb(&mut library.messages);
        }
        if !added {
            self.core.messages.note(format!(
                "Merge to Panorama: {} was in the catalog already, which keeps its edit there",
                file_name(&path)
            ));
        } else {
            self.core
                .messages
                .done(format!("Merged to Panorama: {}", file_name(&path)));
        }
        if running.open {
            self.develop_catalog_photo(photo);
        } else if let Some(library) = &mut self.library {
            if self.module == Module::Library {
                library.reveal(photo);
            } else {
                library.show(photo);
            }
        }
    }
}

/// Whether the photos are as the window's solve read them: one changed
/// since would stitch, then be refused when the panorama is published, so
/// the stitch's thread says so first. Each is a read of the file's start,
/// which a network share can stall, so not on the interface's thread.
fn unchanged(solved: &Solved) -> Result<()> {
    match solved.inputs.iter().find(|input| {
        crate::storage::Identity::read(&input.path).ok().as_ref() != Some(&input.identity)
    }) {
        Some(changed) => anyhow::bail!(
            "{} changed since the window solved it. Open Merge to Panorama again.",
            file_name(&changed.path)
        ),
        None => Ok(()),
    }
}

/// The stitch: the active photo's edit resolved, the panorama stitched as
/// the window showed it and published beside the first photo.
fn run(job: Job, progress: &Mutex<Progress>, cancel: Cancel<'_>) -> Result<Published> {
    let active_path = &job.sources[job.active];
    let active = ActiveEdit::resolve(
        &job.record,
        active_path,
        &job.raw_defaults,
        &job.libraries,
        cancel,
    )?;
    let set = |p: Progress| *progress.lock().unwrap_or_else(|e| e.into_inner()) = p;
    let names = crate::merge_pano::beside(&job.sources[0]);
    let notes = Mutex::new(Vec::new());
    let (_, mut published) = crate::merge_pano::stitch_and_publish(
        &job.sources,
        job.solved,
        &job.options,
        job.gpu,
        job.auto_crop,
        active.active(),
        &job.raw_defaults,
        &job.libraries,
        &names,
        &|stage| set(Progress::Stage(stage)),
        &|line| notes.lock().unwrap_or_else(|e| e.into_inner()).push(line),
        cancel,
    )?;
    published.notes.splice(0..0, active.warnings);
    published
        .notes
        .splice(0..0, notes.into_inner().unwrap_or_else(|e| e.into_inner()));
    Ok(published)
}

/// The window's solve laid out in its projection when that changed, a
/// solve that can't be shown in it saying why; whether it changed, and so
/// needs its picture stitched again.
fn reproject(dialog: &mut Dialog) -> bool {
    let wanted = dialog.projection;
    if let Solve::Done {
        solved,
        shown,
        projection,
        ..
    } = &mut dialog.solve
        && *projection != wanted
    {
        *shown = Shown::of(&solved.solution, wanted);
        *projection = wanted;
        return true;
    }
    false
}

/// Each place's thumbnail, upright, as the Library has it: its reference
/// photo's, `cached` (the preview cache's, read one after another through
/// one connection), else made by `make` (from the file's embedded preview,
/// several side by side). `None` for one that can't be read, or whose
/// reading panicked: a preview the solve never parsed mustn't fail it.
/// All `None` soon after `cancel` is set.
fn thumbnails(
    solution: &Solution,
    sources: &[PathBuf],
    cached: &mut dyn FnMut(&Path) -> Option<image::RgbImage>,
    make: &(dyn Fn(&Path) -> Option<image::RgbImage> + Sync),
    cancel: Cancel<'_>,
) -> Vec<Option<Thumbnail>> {
    use rayon::prelude::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let found: Vec<(Option<&PathBuf>, Option<image::RgbImage>)> = solution
        .positions
        .iter()
        .map(|place| {
            let path = sources
                .get(place.reference)
                .filter(|_| !cancel.is_cancelled());
            let image = path.and_then(|p| catch_unwind(AssertUnwindSafe(|| cached(p))).ok()?);
            (path, image)
        })
        .collect();
    found
        .into_par_iter()
        .map(|(path, image)| {
            let image = match image {
                Some(image) => image,
                None if cancel.is_cancelled() => return None,
                None => catch_unwind(AssertUnwindSafe(|| make(path?))).ok()??,
            };
            Some(Thumbnail {
                width: image.width(),
                height: image.height(),
                pixels: image.pixels().map(|p| p.0).collect(),
            })
        })
        .collect()
}

/// The solve drawn: its picture, scaled to the window (each place's frame
/// outlined where there are no thumbnails), and Auto Crop dashed over it,
/// what it leaves out dimmed; while solving, how far it is; and why the
/// photos can't be merged, when they can't.
fn preview(ui: &mut egui::Ui, dialog: &Dialog, palette: &crate::app::ui::theme::Palette) {
    use crate::app::ui::design::{Tone, radius, space, text};
    let width = ui.available_width();
    let solved = dialog.solution().filter(|_| dialog.problem.is_none());
    // As tall as the panorama is for its width, within reason.
    let height = solved.map_or(150., |s| {
        let [cw, ch] = s.canvas.map(|v| v as f32);
        ((width - 24.) * ch / cw + 24.).clamp(110., 240.)
    });
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, radius::SMALL, palette.tone(Tone::WELL));
    let inner = rect.shrink(12.);
    let lines = |first: &str, second: Option<&str>, tone: Tone| {
        let galley = |line: &str, size, tone| {
            ui.fonts_mut(|f| {
                f.layout(
                    line.to_owned(),
                    egui::FontId::proportional(size),
                    palette.tone(tone),
                    inner.width() - 2. * space::L,
                )
            })
        };
        let top = galley(first, text::LABEL, tone);
        let bottom = second.map(|s| galley(s, text::LABEL, Tone::MUTED));
        let total = top.size().y + bottom.as_ref().map_or(0., |b| space::XS + b.size().y);
        let mut y = rect.center().y - total / 2.;
        for g in std::iter::once(top).chain(bottom) {
            let x = rect.center().x - g.size().x / 2.;
            let h = g.size().y;
            painter.galley(egui::pos2(x, y), g, palette.tone(Tone::TEXT));
            y += h + space::XS;
        }
    };
    if let Some(problem) = &dialog.problem {
        lines(problem, Some("Choose other photos to merge."), Tone::STRONG);
        return;
    }
    match &dialog.solve {
        Solve::Done {
            shown: Ok(shown), ..
        } => {
            let [cw, ch] = shown.solution.canvas.map(|v| v as f32);
            let scale = (inner.width() / cw).min(inner.height() / ch);
            let size = egui::Vec2::new(cw * scale, ch * scale);
            let area = egui::Rect::from_center_size(inner.center(), size);
            let at =
                |p: [f64; 2]| area.min + egui::Vec2::new(p[0] as f32 * scale, p[1] as f32 * scale);
            if let Some(texture) = &shown.texture {
                painter.image(
                    texture.id(),
                    area,
                    egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
            } else {
                // No thumbnails: the frames' outlines stand in.
                let stroke = egui::Stroke::new(1., palette.tone(Tone::SECONDARY));
                for outline in &shown.outlines {
                    painter.add(egui::Shape::closed_line(
                        outline.iter().copied().map(at).collect(),
                        stroke,
                    ));
                }
            }
            if dialog.auto_crop
                && let Some([l, t, r, b]) = shown.crop
            {
                let crop = egui::Rect::from_min_max(
                    area.min + egui::Vec2::new(l * size.x, t * size.y),
                    area.min + egui::Vec2::new(r * size.x, b * size.y),
                );
                if shown.texture.is_some() {
                    // What Auto Crop leaves out, dimmed.
                    let shade = egui::Color32::from_black_alpha(140);
                    for part in [
                        egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, crop.min.y)),
                        egui::Rect::from_min_max(egui::pos2(area.min.x, crop.max.y), area.max),
                        egui::Rect::from_min_max(
                            egui::pos2(area.min.x, crop.min.y),
                            egui::pos2(crop.min.x, crop.max.y),
                        ),
                        egui::Rect::from_min_max(
                            egui::pos2(crop.max.x, crop.min.y),
                            egui::pos2(area.max.x, crop.max.y),
                        ),
                    ] {
                        painter.rect_filled(part, 0., shade);
                    }
                }
                let corners = [
                    crop.left_top(),
                    crop.right_top(),
                    crop.right_bottom(),
                    crop.left_bottom(),
                    crop.left_top(),
                ];
                // Over the picture, a light line shows on sky and ground
                // alike; over the outlines, the accent.
                let line = if shown.texture.is_some() {
                    egui::Color32::from_white_alpha(230)
                } else {
                    palette.accent()
                };
                painter.extend(egui::Shape::dashed_line(
                    &corners,
                    egui::Stroke::new(1.5, line),
                    6.,
                    4.,
                ));
            }
        }
        Solve::Done {
            shown: Err(why), ..
        } => {
            lines(why, Some("Choose another projection."), Tone::STRONG);
        }
        Solve::Failed(why) => {
            lines(
                why,
                Some("Choose other photos, or leave out the ones named."),
                Tone::STRONG,
            );
        }
        Solve::Solving { progress, .. } => {
            let stage = *progress.lock().unwrap_or_else(|e| e.into_inner());
            let n = dialog.photos.len().max(1);
            let (line, done) = match stage {
                None => ("Reading the photos…".to_owned(), 0.),
                Some(Stage::Decode(i)) => (
                    format!("Reading {} of {n}…", (i + 1).min(n)),
                    0.9 * (i + 1) as f32 / n as f32,
                ),
                Some(Stage::Match) => ("Matching…".to_owned(), 0.92),
                Some(Stage::Solve) => ("Solving…".to_owned(), 0.96),
            };
            painter.text(
                rect.center() - egui::Vec2::new(0., 10.),
                egui::Align2::CENTER_CENTER,
                line,
                egui::FontId::proportional(text::LABEL),
                palette.tone(Tone::MUTED),
            );
            let bar = egui::Rect::from_center_size(
                rect.center() + egui::Vec2::new(0., 12.),
                egui::Vec2::new(220., 4.),
            );
            painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
            painter.rect_filled(
                egui::Rect::from_min_size(bar.min, egui::Vec2::new(bar.width() * done, 4.)),
                radius::SMALL,
                palette.tone(Tone::SECONDARY),
            );
        }
    }
}

/// The solve's summary line: the photos and places, the field, and the
/// canvas.
fn summary(s: &Solution, photos: usize) -> String {
    let [lon, lat] = s.extent;
    let [w, h] = s.canvas;
    format!(
        "{} in {} · {:.0}° × {:.0}° · {} × {} px ({:.0} MP)",
        crate::app::ui::widgets::plural(photos, "photo", "photos"),
        crate::app::ui::widgets::plural(s.positions.len(), "place", "places"),
        lon[1] - lon[0],
        lat[1] - lat[0],
        w,
        h,
        (w * h) as f64 / 1e6,
    )
}

/// What Merge exposures (HDR) says beside it: how many of solve `s`'s
/// places have more than one exposure. `None` when none has.
fn brackets(s: &Solution) -> Option<String> {
    let kept: Vec<usize> = s
        .positions
        .iter()
        .map(|p| p.shots.iter().filter(|&&i| s.shots[i].kept).count())
        .filter(|&n| n > 1)
        .collect();
    let most = *kept.iter().max()?;
    let up_to = if kept.iter().all(|&n| n == most) {
        ""
    } else {
        "up to "
    };
    Some(if kept.len() == 1 {
        format!("1 place has {most} exposures")
    } else {
        format!("{} places have {up_to}{most} exposures", kept.len())
    })
}

fn projection_name(p: Projection) -> &'static str {
    match p {
        Projection::Spherical => "Spherical",
        Projection::Cylindrical => "Cylindrical",
        Projection::Perspective => "Perspective",
    }
}

/// Why `photos` (their names and files, with their `cameras`) can't be a
/// panorama, as far as the catalog tells; the solve checks the files
/// themselves.
fn problem(photos: &[(&str, &Path)], cameras: &[Option<String>]) -> Option<String> {
    if photos.len() < 2 {
        return Some("A panorama needs two photos or more.".to_owned());
    }
    for (i, (name, path)) in photos.iter().enumerate() {
        if photos[..i].iter().any(|(_, other)| other == path) {
            return Some(format!(
                "{name} is chosen twice, with a virtual copy: choose each photo once."
            ));
        }
    }
    let mut known: Vec<&str> = cameras.iter().filter_map(|c| c.as_deref()).collect();
    known.sort_unstable();
    known.dedup();
    if let [first, second, ..] = known[..] {
        return Some(format!(
            "The photos were taken with more than one camera: {first} and {second}."
        ));
    }
    None
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests;
