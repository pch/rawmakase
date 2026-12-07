//! Extensions' mask generators (`[[mask-generator]]`, docs/extensions/manifest.md)
//! from the app's side: the tiles they offer in the Masking drawer, the
//! generator a saved raster names, and their `mask.generate` and `mask.setup`
//! requests.
//!
//! A request goes through the same state machine as Select Subject's
//! ([`crate::app::develop::tools::subject_mask`]): one at a time, its result
//! checked by load, task generation and the masks' `Guard` before it becomes
//! one History step. What differs is who answers it:
//!
//! 1. On the selection worker thread, [`prepare`] renders the photo as the
//!    model sees it, writes it into an input buffer leased from the
//!    extension's [`Ledger`], allocates the coverage buffer beside it, and
//!    names the pixels with [`image_key`].
//! 2. On the UI thread the request is sent ([`Host::generate_mask`]) with a
//!    [`GENERATE_DEADLINE`]; its one outcome comes back as
//!    [`Outcome::Mask`](super::host::Outcome::Mask), whether the program answered,
//!    crashed, hung, was disabled or let the deadline pass.
//! 3. An answer goes back to the worker thread with the buffers it wrote:
//!    [`finish`] copies the coverage out, checks its size, turns all-zero
//!    coverage or `empty` into the matching failure, and keeps the rest as an
//!    unsaved raster whose [`BitmapSource`] names the generator's provenance,
//!    the model and [`input_identity`].
//!
//! Cancelling, a new photo or a stale result leave the request's buffers to
//! the host, which keeps their lease until the program answers
//! (docs/extensions/protocol.md#leases).
//!
use super::host::{Extension, Host, Pending};
use crate::app::develop::tools::subject_mask::types::{Done, Failure, Feature, Generated};
use crate::app::develop::tools::subject_mask::worker::{keep, render_input_region};
use crate::app::worker::Event;
use crate::camera_data::CameraImage;
use crate::develop::masks::{SelectionCrop, SelectionFocus, paste_cropped_coverage};
use crate::model::masks::{BitmapSource, FEATURE_OBJECT, FEATURE_SKY, FEATURE_SUBJECT};
use crate::model::recipe::Recipe;
use crate::storage::mask_assets::MAX_SIDE;
use rawmakase_extensions::protocol::buffer::{Access, Buffer, Meaning, Region, Sample, Space};
use rawmakase_extensions::protocol::manifest::{AI_MASKS, Input, LEGACY_PROVENANCE};
use rawmakase_extensions::protocol::message::NeedsSetup;
use rawmakase_extensions::protocol::method::{
    AppRequest, EmptyMask, MaskGenerate, MaskGenerated, MaskSetup,
};
use rawmakase_extensions::protocol::viewer::ViewerInput;
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use rawmakase_extensions::shm::{Buffers, Ledger, Returned};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long `mask.generate` may take: a remote worker may take up to three
/// minutes, as Select Subject's does today.
pub const GENERATE_DEADLINE: Duration = Duration::from_secs(200);
/// How long `mask.setup` may take. Progress doesn't extend it; a download
/// that takes longer is cancelled, and resumes at the next Download.
pub const SETUP_DEADLINE: Duration = Duration::from_secs(3600);

/// One of an extension's mask generators as a request asks it: through one
/// of its tiles, or as the generator a saved raster names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub extension: String,
    /// The generator's id within its extension.
    pub generator: String,
    /// The tile's name: the new mask's, and its History step's.
    pub name: String,
    /// Whether a new component is inverted (a Background-style tile).
    pub invert: bool,
    /// What its rasters record as their source.
    pub provenance: String,
    /// It takes `none`: an automatic mask.
    pub auto: bool,
    /// It takes `prompt`: picked in parts with clicks and boxes, when it
    /// takes no `none`.
    pub prompt: bool,
    /// The manifest's `prompt-hint`.
    pub hint: Option<String>,
}

impl Offer {
    /// The new mask's name, and its History step's.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Which of the bundled AI masks' selections it is: the only generators
    /// that may record `subject` or `sky`, and Object, whose provenance only
    /// that extension's `object` generator has. The drawer gives them their
    /// own icons and wording.
    pub fn feature(&self) -> Option<Feature> {
        match self.provenance.as_str() {
            FEATURE_SKY => Some(Feature::Sky),
            FEATURE_OBJECT => Some(Feature::Object),
            FEATURE_SUBJECT if self.invert => Some(Feature::Background),
            FEATURE_SUBJECT => Some(Feature::Subject),
            _ => None,
        }
    }
    /// Whether it aims with clicks and a box: Sky doesn't.
    pub fn takes_prompt(&self) -> bool {
        self.prompt
    }
    /// Whether it makes a mask by itself.
    pub fn takes_none(&self) -> bool {
        self.auto
    }
    /// The line shown while aiming at something new.
    pub fn aim_hint(&self) -> String {
        self.hint
            .clone()
            .unwrap_or_else(|| "Click it on the photo, or drag a box around it".into())
    }
}

/// A mask generator's setup, while it runs or after it failed.
#[derive(Clone, Debug, PartialEq)]
pub enum Setup {
    /// Sent, with the program's last progress.
    Running {
        done: Option<f64>,
        text: Option<String>,
    },
    /// It failed, with why.
    Failed(String),
}

impl Extension {
    /// `generator` offered as `name`, inverted or not.
    fn offer(
        &self,
        generator: &rawmakase_extensions::protocol::manifest::MaskGenerator,
        name: &str,
        invert: bool,
    ) -> Offer {
        Offer {
            extension: self.id().to_string(),
            generator: generator.id.clone(),
            name: name.to_string(),
            invert,
            provenance: generator.provenance(self.id()),
            auto: generator.input.contains(&Input::None),
            prompt: generator.input.contains(&Input::Prompt),
            hint: generator.prompt_hint.clone(),
        }
    }
}

impl Host {
    /// The tiles of the enabled extensions' mask generators, for the Masking
    /// drawer, each with why it can't run now (a Failed extension, a program
    /// missing). Disabled extensions offer none.
    pub fn mask_tiles(&self) -> Vec<(Offer, Option<String>)> {
        let mut tiles = Vec::new();
        for e in self.extensions.iter().filter(|e| e.enabled()) {
            let why = e.can_run().err();
            for g in &e.manifest.mask_generators {
                for tile in &g.tiles {
                    tiles.push((e.offer(g, &tile.name, tile.invert), why.clone()));
                }
            }
        }
        tiles
    }

    /// The generator whose rasters record `provenance`, for picking the parts
    /// of one or regenerating it: named as its tile of the same inversion is, else by
    /// its id. `Err` says why it can't run: its extension is disabled, Failed
    /// or not installed at all. Saved masks render either way.
    pub fn mask_generator(&self, provenance: &str, invert: bool) -> Result<Offer, String> {
        let found = self.extensions.iter().find_map(|e| {
            let g = e
                .manifest
                .mask_generators
                .iter()
                .find(|g| g.provenance(e.id()) == provenance)?;
            let name = g
                .tiles
                .iter()
                .find(|t| t.invert == invert)
                .or(g.tiles.first())
                .map_or(g.id.as_str(), |t| t.name.as_str());
            Some((e, e.offer(g, name, invert)))
        });
        match found {
            Some((e, offer)) => e.can_run().map(|()| offer),
            None => Err(match provenance.split_once('/') {
                Some((extension, _)) => {
                    format!("Made by {extension}, which isn't installed")
                }
                // Subject's and Sky's, saved before extensions or since.
                None if LEGACY_PROVENANCE.contains(&provenance) => {
                    format!("Made by {AI_MASKS}, which isn't installed")
                }
                None => format!("Made by {provenance}, which isn't installed"),
            }),
        }
    }

    /// Where a raster recording `provenance` came from, for the component
    /// settings: its generator's extension by name, whatever its state, or
    /// that none here has it.
    pub fn mask_source_text(&self, provenance: &str) -> String {
        for e in &self.extensions {
            if let Some(g) = e
                .manifest
                .mask_generators
                .iter()
                .find(|g| g.provenance(e.id()) == provenance)
            {
                return format!("Made by {} ({})", e.name(), g.id);
            }
        }
        match provenance.split_once('/') {
            Some((extension, _)) => format!("Made by {extension}, which isn't installed"),
            None => format!("Made by {provenance}"),
        }
    }

    /// Whether `offer`'s extension can take a request now, and still has its
    /// generator.
    pub fn mask_ready(&self, offer: &Offer) -> Result<(), String> {
        let e = self
            .get(&offer.extension)
            .ok_or_else(|| format!("{} isn't installed", offer.extension))?;
        if !e
            .manifest
            .mask_generators
            .iter()
            .any(|g| g.id == offer.generator)
        {
            return Err(format!("{} no longer has {}", e.name(), offer.generator));
        }
        if self.closed {
            return Err("RAWmakase is quitting".into());
        }
        e.can_run()
    }

    /// Where `extension` is in its lifecycle: a request captures it when it
    /// starts, and is void once it differs (the extension was disabled,
    /// uninstalled, loaded again, or its program crashed or hung meanwhile).
    /// `None` once it isn't loaded at all.
    pub fn mask_lifecycle(&self, extension: &str) -> Option<u64> {
        self.get(extension)
            .map(|e| e.lifecycle.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// What `extension`'s requests' buffers are leased against.
    pub fn mask_ledger(&self, extension: &str) -> Option<Ledger> {
        self.get(extension).map(|e| e.ledger.clone())
    }

    /// Sends `mask.generate` with `buffers` to `offer`'s extension, starting
    /// its program first when it isn't running. Returns the ticket its
    /// [`Outcome::Mask`](super::host::Outcome::Mask) comes back with.
    pub fn generate_mask(
        &mut self,
        offer: &Offer,
        params: MaskGenerate,
        buffers: Buffers,
    ) -> Result<u64, String> {
        self.mask_ready(offer)?;
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        #[cfg(any(test, feature = "test-support"))]
        self.masks_sent.push(params.clone());
        self.send(
            &offer.extension,
            AppRequest::MaskGenerate(params),
            Pending::Mask { ticket },
            Some(buffers),
        )?;
        Ok(ticket)
    }

    /// Cancels mask request `ticket` of `extension`, if it is still in
    /// flight: the program is told, and a reply it sends after is dropped.
    /// The request's buffers stay leased until that reply.
    pub fn cancel_mask(&mut self, extension: &str, ticket: u64) {
        let Some(run) = self
            .extensions
            .iter_mut()
            .find(|e| e.id() == extension)
            .and_then(|e| e.run.as_mut())
        else {
            return;
        };
        run.retain_queued(|q| q.pending != Pending::Mask { ticket });
        let sent = run
            .requests
            .iter()
            .find(|(_, p)| **p == Pending::Mask { ticket })
            .map(|(id, _)| *id);
        if let Some(id) = sent {
            run.requests.remove(&id);
            run.session.cancel(id);
        }
    }

    /// What `extension`'s program last said of the mask request it is
    /// answering, while that request waits for its outcome.
    pub fn mask_progress(&self, extension: &str) -> Option<&str> {
        let (ticket, text) = self.get(extension)?.mask_progress.as_ref()?;
        self.mask_in_flight(extension, *ticket)
            .then_some(text.as_str())
    }

    /// Whether mask request `ticket` of `extension` is still waiting for its
    /// outcome.
    pub fn mask_in_flight(&self, extension: &str, ticket: u64) -> bool {
        self.get(extension)
            .and_then(|e| e.run.as_ref())
            .is_some_and(|run| run.pending().any(|p| *p == Pending::Mask { ticket }))
    }

    /// Sends `mask.setup` for `generator` of `extension`: the Download of the
    /// setup card. Its progress shows in [`Host::mask_setup`] until its
    /// [`Outcome::MaskSetup`](super::host::Outcome::MaskSetup).
    pub fn setup_mask(&mut self, extension: &str, generator: &str) -> Result<(), String> {
        if matches!(
            self.mask_setup(extension, generator),
            Some(Setup::Running { .. })
        ) {
            return Ok(());
        }
        let request = AppRequest::MaskSetup(MaskSetup {
            generator: generator.to_string(),
        });
        let pending = Pending::MaskSetup {
            generator: generator.to_string(),
        };
        let result = self.send(extension, request, pending, None);
        if let Some(index) = self.index(extension) {
            let state = match &result {
                Ok(()) => Setup::Running {
                    done: None,
                    text: None,
                },
                Err(why) => Setup::Failed(why.clone()),
            };
            self.extensions[index]
                .setups
                .insert(generator.to_string(), state);
        }
        result
    }

    /// Cancels the setup of `generator` of `extension`.
    pub fn cancel_mask_setup(&mut self, extension: &str, generator: &str) {
        let Some(index) = self.index(extension) else {
            return;
        };
        let e = &mut self.extensions[index];
        e.setups.remove(generator);
        let Some(run) = e.run.as_mut() else { return };
        let pending = Pending::MaskSetup {
            generator: generator.to_string(),
        };
        run.retain_queued(|q| q.pending != pending);
        let sent = run
            .requests
            .iter()
            .find(|(_, p)| **p == pending)
            .map(|(id, _)| *id);
        if let Some(id) = sent {
            run.requests.remove(&id);
            run.session.cancel(id);
        }
    }

    /// The setup of `generator` of `extension`, while it runs or after it
    /// failed.
    pub fn mask_setup(&self, extension: &str, generator: &str) -> Option<&Setup> {
        self.get(extension)?.setups.get(generator)
    }

    /// The mask requests sent so far, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn masks_sent(&self) -> &[MaskGenerate] {
        &self.masks_sent
    }
}

/// What a request's error means to the drawer: `needs_setup` asks for its
/// setup, `unavailable` and anything else say why, and a cancelled or
/// disabled request says nothing.
pub fn failure(error: RemoteError) -> Failure {
    match error.code {
        ErrorCode::Cancelled | ErrorCode::Disabled => Failure::Cancelled,
        ErrorCode::NeedsSetup => match NeedsSetup::read(&error.message) {
            Some(setup) => Failure::NeedsSetup(setup),
            // A message this version doesn't read shows as plain text.
            None => Failure::Failed(error.message),
        },
        ErrorCode::Unavailable => Failure::RuntimeUnavailable(error.message),
        _ => Failure::Failed(error.message),
    }
}

/// A rendered selection input kept so switching scopes or refining edges of
/// the same pick skips re-developing the RAW photo on CPU.
#[derive(Clone, Debug)]
pub struct CachedInput {
    pub width: u32,
    pub height: u32,
    pub rgb: Arc<Vec<u8>>,
    pub image_key: String,
    pub crop: Option<SelectionCrop>,
}

/// A request's input to render on the worker thread, as it was asked for.
pub struct Prepare {
    pub load: u64,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    pub image: Arc<CameraImage>,
    pub recipe: Recipe,
    pub ledger: Ledger,
    pub generator: String,
    pub input: Option<ViewerInput>,
    /// Visible photo region in `[0, 1]²` image-frame space, used to crop
    /// zoomed-in click prompts so fine details keep native resolution.
    pub viewport: Option<[f32; 4]>,
    /// Optional area-ordered candidate index to request from the generator.
    pub candidate: Option<u8>,
    /// Optional edge refinement settings to pass to the generator.
    pub edge: Option<rawmakase_extensions::protocol::method::MaskEdge>,
    /// Previously rendered input for the same photo content and focus, when
    /// re-running the same pick with a different scope or edge setting.
    pub cached_input: Option<CachedInput>,
}

/// A request's input, rendered into its buffers, or why it couldn't be.
pub struct Prepared {
    pub load: u64,
    pub generation: u64,
    pub result: Result<Ready, Failure>,
}

/// A request ready to send. Dropping it lets go of its buffers.
pub struct Ready {
    pub params: MaskGenerate,
    pub buffers: Buffers,
    /// Present when the input was cropped to a padded sub-region around a small
    /// prompt box, so [`finish`] can paste the coverage back into the full
    /// image frame.
    pub crop: Option<SelectionCrop>,
    /// Rendered RGB input and digest for reuse when switching scopes or
    /// refining edges of this same pick.
    pub cached_input: CachedInput,
}

/// Remaps a prompt's normalised `[0, 1]²` image-frame coordinates into the
/// cropped sub-region `rect = [x0, y0, x1, y1]`.
fn remap_input_for_crop(input: ViewerInput, rect: [f32; 4]) -> ViewerInput {
    let [x0, y0, x1, y1] = rect;
    let span_x = (x1 - x0).max(1e-6);
    let span_y = (y1 - y0).max(1e-6);
    let map_x = |x: f32| ((x - x0) / span_x).clamp(0.0, 1.0);
    let map_y = |y: f32| ((y - y0) / span_y).clamp(0.0, 1.0);
    match input {
        ViewerInput::Prompt { clicks, bounds } => ViewerInput::Prompt {
            clicks: clicks
                .into_iter()
                .map(|c| rawmakase_extensions::protocol::viewer::Click {
                    x: map_x(c.x),
                    y: map_y(c.y),
                    positive: c.positive,
                })
                .collect(),
            bounds: bounds.map(|b| rawmakase_extensions::protocol::viewer::Bounds {
                x0: map_x(b.x0),
                y0: map_y(b.y0),
                x1: map_x(b.x1),
                y1: map_y(b.y1),
            }),
        },
        other => other,
    }
}

/// Which sub-region of the photo to crop for `input`, if any: a dragged box
/// takes precedence, and click-only prompts use the zoomed-in `viewport` when
/// every click lies inside it.
fn selection_focus(
    input: Option<&ViewerInput>,
    viewport: Option<[f32; 4]>,
) -> Option<SelectionFocus> {
    match input {
        Some(ViewerInput::Prompt {
            bounds: Some(b), ..
        }) => Some(SelectionFocus::Box([b.x0, b.y0, b.x1, b.y1])),
        Some(ViewerInput::Prompt {
            clicks,
            bounds: None,
        }) if !clicks.is_empty() => viewport.and_then(|v| {
            let inside = clicks
                .iter()
                .all(|c| c.x >= v[0] && c.x <= v[2] && c.y >= v[1] && c.y <= v[3]);
            inside.then_some(SelectionFocus::Viewport(v))
        }),
        _ => None,
    }
}

/// Renders the photo for a request into its buffers: an input of 8-bit sRGB,
/// sealed once written, and a zeroed coverage of the same size. When the
/// request carries a small prompt box, or a click inside a zoomed-in viewport,
/// only that sub-region is rendered at full detail and the prompt is remapped
/// into that crop. Runs on the selection worker thread.
pub fn prepare(job: Prepare) -> Event {
    let result = (|| {
        if job.cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled);
        }
        let cached_input = match job.cached_input {
            Some(cached) => cached,
            None => {
                let focus = selection_focus(job.input.as_ref(), job.viewport);
                let (width, height, rgb, crop) =
                    render_input_region(&job.image, &job.recipe, focus, &job.cancel)?;
                let image_key = image_key(width, height, &rgb);
                CachedInput {
                    width,
                    height,
                    rgb: Arc::new(rgb),
                    image_key,
                    crop,
                }
            }
        };
        let (width, height, crop) = (cached_input.width, cached_input.height, cached_input.crop);
        let input = match (job.input, crop) {
            (Some(input), Some(crop)) => Some(remap_input_for_crop(input, crop.rect)),
            (input, _) => input,
        };
        let image_key = cached_input.image_key.clone();
        let refused = |e: RemoteError| Failure::Failed(e.message);
        let mut buffers = Buffers::new(&job.ledger);
        let image = buffers
            .input(cached_input.rgb.len() as u64, |bytes| {
                bytes.copy_from_slice(&cached_input.rgb);
            })
            .map_err(refused)?;
        let coverage = buffers
            .output(u64::from(width) * u64::from(height))
            .map_err(refused)?;
        // Buffer pixels per pixel of the photo (or crop), along its long side.
        let long = match crop {
            Some(c) => {
                let cw = (c.rect[2] - c.rect[0]) * c.full_width as f32;
                let ch = (c.rect[3] - c.rect[1]) * c.full_height as f32;
                cw.max(ch).max(1.0)
            }
            None => job.image.width.max(job.image.height).max(1) as f32,
        };
        let region = Region {
            space: Space::ImageFrame,
            rect: [0., 0., 1., 1.],
            scale: width.max(height) as f32 / long,
            overlap: 0,
        };
        let image = Buffer {
            handle: image,
            bytes: cached_input.rgb.len() as u64,
            width,
            height,
            stride: width * 3,
            channels: 3,
            sample: Sample::U8,
            meaning: MaskGenerate::IMAGE,
            region,
            access: Access::Read,
        };
        let coverage = Buffer {
            handle: coverage,
            bytes: u64::from(width) * u64::from(height),
            stride: width,
            channels: 1,
            meaning: Meaning::Coverage,
            access: Access::Write,
            ..image
        };
        let params = MaskGenerate {
            generator: job.generator,
            input,
            image,
            coverage,
            image_key,
            candidate: job.candidate,
            edge: job.edge.filter(|e| !e.is_default()),
        };
        params.validate().map_err(refused)?;
        // Refused before the model runs, not once its answer is recorded.
        if let Some(refusal) = params.input.as_ref().and_then(unsupported) {
            return Err(refusal);
        }
        Ok(Ready {
            params,
            buffers,
            crop,
            cached_input,
        })
    })();
    Event::MaskPrepared(Box::new(Prepared {
        load: job.load,
        generation: job.generation,
        result,
    }))
}

/// A request's answer to keep, with what it was asked: the job's captured
/// inputs, and the buffers the program wrote.
pub struct Finish {
    pub load: u64,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    pub asked: MaskGenerate,
    pub answer: MaskGenerated,
    pub buffers: Returned,
    pub provenance: String,
    pub crop: Option<SelectionCrop>,
}

/// Copies the coverage out of a request's buffers and keeps it as an
/// unsaved raster, on the selection worker thread. The buffers' lease ends
/// when this returns.
pub fn finish(job: Finish) -> Event {
    let result = (|| {
        let coverage = &job.asked.coverage;
        let (width, height) = (coverage.width, coverage.height);
        let data = copy_out(job.buffers.read(coverage.handle), width, height)?;
        drop(job.buffers);
        if job.cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled);
        }
        let empty = match job.answer.empty {
            Some(EmptyMask::NoSubject) => Failure::NoSubject,
            Some(EmptyMask::NoSky) => Failure::NoSky,
            Some(EmptyMask::NothingThere) => Failure::NothingThere,
            None if job.asked.input.is_some() => Failure::NothingThere,
            None => Failure::NothingFound,
        };
        if job.answer.empty.is_some() || data.iter().all(|v| *v == 0) {
            return Err(empty);
        }
        let input = input_identity(&job.asked, &job.answer.model_key)?;
        let (width, height, data) = match job.crop {
            Some(crop) => paste_cropped_coverage(width, height, &data, crop, MAX_SIDE),
            None => (width, height, data),
        };
        let mut generated = keep(
            width,
            height,
            data,
            empty,
            BitmapSource {
                feature: job.provenance,
                model: job.answer.model,
                input,
            },
        )?;
        generated.candidate = job.answer.candidate;
        generated.candidates = job.answer.candidates;
        Ok(generated)
    })();
    done(job.load, job.generation, result)
}

/// A request's outcome for the state machine.
pub fn done(load: u64, generation: u64, result: Result<Generated, Failure>) -> Event {
    Event::Selection(Box::new(Done {
        load,
        generation,
        result,
    }))
}

/// The coverage of `width` by `height` an output holds, rows packed. Refused
/// when it is larger than a raster may be, or the output smaller than the
/// coverage asked for.
pub fn copy_out(output: Option<&[u8]>, width: u32, height: u32) -> Result<Vec<u8>, Failure> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(Failure::Failed(format!(
            "a {width}x{height} coverage is larger than a mask raster may be"
        )));
    }
    let len = width as usize * height as usize;
    match output {
        Some(bytes) if bytes.len() >= len => Ok(bytes[..len].to_vec()),
        Some(bytes) => Err(Failure::Failed(format!(
            "the coverage is {} bytes, not {len}",
            bytes.len()
        ))),
        None => Err(Failure::Failed("the request's coverage is missing".into())),
    }
}

/// The digest of a request's image: its size, its pixels and the version of
/// how they were rendered
/// ([`selection_image_key`](crate::develop::masks::selection_image_key)).
pub fn image_key(width: u32, height: u32, rgb: &[u8]) -> String {
    crate::develop::masks::selection_image_key(width, height, rgb)
}

/// What a raster records as made from: the image, the model's `model_key`,
/// the generator and what it was asked
/// ([`selection_input_identity`](crate::develop::masks::selection_input_identity)),
/// with what the viewer collected as the engine names it. A mask generator
/// takes no input but a prompt (the manifest refuses others), so another kind
/// is refused here too rather than recorded in a form nobody chose.
pub fn input_identity(asked: &MaskGenerate, model_key: &str) -> Result<String, Failure> {
    use crate::develop::masks::{PromptClick, SelectionAsked, selection_input_identity};
    let identity =
        |input| selection_input_identity(&asked.image_key, model_key, &asked.generator, input);
    let base = match &asked.input {
        None => identity(SelectionAsked::Auto),
        Some(ViewerInput::Prompt { clicks, bounds }) => {
            let clicks: Vec<PromptClick> = clicks
                .iter()
                .map(|c| PromptClick {
                    x: c.x,
                    y: c.y,
                    positive: c.positive,
                })
                .collect();
            identity(SelectionAsked::Prompt {
                clicks: &clicks,
                bounds: bounds.map(|b| [b.x0, b.y0, b.x1, b.y1]),
            })
        }
        Some(
            other @ (ViewerInput::Point { .. }
            | ViewerInput::Points { .. }
            | ViewerInput::Box { .. }),
        ) => return Err(unsupported(other).expect("not a prompt")),
    };
    if asked.candidate.is_none() && asked.edge.is_none() {
        return Ok(base);
    }
    let mut text = base;
    if let Some(c) = asked.candidate {
        text.push_str(&format!("|c={c}"));
    }
    if let Some(edge) = asked.edge {
        let mode = match edge.mode {
            rawmakase_extensions::protocol::method::MaskEdgeMode::Crisp => "crisp",
            rawmakase_extensions::protocol::method::MaskEdgeMode::Soft => "soft",
        };
        let shift = if edge.shift == 0.0 {
            0.0f32
        } else {
            edge.shift
        };
        let feather = if edge.feather == 0.0 {
            0.0f32
        } else {
            edge.feather
        };
        text.push_str(&format!(
            "|e={mode},{:08x},{:08x}",
            shift.to_bits(),
            feather.to_bits()
        ));
    }
    Ok(format!(
        "{:016x}",
        rawmakase_model::storage::fnv1a(rawmakase_model::storage::FNV_OFFSET, text.as_bytes())
    ))
}

/// Why a mask generator can't be given `input`, if it can't: it takes a
/// prompt or nothing, as its manifest says.
fn unsupported(input: &ViewerInput) -> Option<Failure> {
    let kind = match input {
        ViewerInput::Prompt { .. } => return None,
        ViewerInput::Point { .. } => "point",
        ViewerInput::Points { .. } => "points",
        ViewerInput::Box { .. } => "box",
    };
    Some(Failure::Failed(format!(
        "a mask generator takes no {kind} input"
    )))
}

#[cfg(test)]
mod tests;
