//! Generating automatic AI masks (`Subject`, `Sky`, `Background`) for target
//! photos during a batch Sync or Paste.
//!
//! A batch runs on a worker thread ([`super::synchronize_with`]), while the
//! extensions host ([`ExtensionsHost`]) lives on the UI thread. [`BatchMaskHost`]
//! and [`BatchMaskClient`] bridge the two: when a target photo lacks a raster
//! for a `Subject` or `Sky` mask component, the worker renders the photo's
//! selection input into buffers leased from the extension's [`Ledger`], sends
//! the request to the UI thread and waits for its
//! [`Outcome::Mask`](crate::app::extensions::host::Outcome::Mask) reply while
//! polling [`Cancel`]. At most one mask request from a batch is in flight at a
//! time, bounding memory and matching the AI masks extension's serial model
//! execution.
use crate::app::develop::tools::subject_mask::types::Failure;
use crate::app::extensions::host::Host as ExtensionsHost;
use crate::app::extensions::mask_generator::{self, Offer};
use crate::app::library::batch_progress::BatchProgress;
use crate::app::shell::host::Wake;
use crate::camera_data::CameraImage;
use crate::model::masks::{
    BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SKY, FEATURE_SUBJECT,
};
use crate::model::recipe::Recipe;
use crate::model::settings_groups::GeneratedRaster;
use crate::storage::bitmaps::Bitmap;
use crate::storage::mask_assets;
use anyhow::{Result, anyhow};
use rawmakase_cancel::Cancel;
use rawmakase_extensions::protocol::buffer::{Access, Buffer, Meaning, Region, Sample, Space};
use rawmakase_extensions::protocol::method::{MaskGenerate, MaskGenerated};
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use rawmakase_extensions::shm::{Buffers, Ledger, Returned};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

type BatchMaskReply = Result<(MaskGenerated, Returned), RemoteError>;

struct BatchMaskCall {
    offer: Offer,
    params: MaskGenerate,
    buffers: Buffers,
    reply: mpsc::SyncSender<BatchMaskReply>,
}

/// UI-thread half of batch AI mask generation, held by the editor while a Sync
/// or Paste batch runs.
pub struct BatchMaskHost {
    rx: mpsc::Receiver<BatchMaskCall>,
    progress: Arc<BatchProgress>,
    in_flight: Option<InFlight>,
}

struct InFlight {
    extension: String,
    ticket: u64,
    lifecycle: Option<u64>,
    reply: mpsc::SyncSender<BatchMaskReply>,
}

impl BatchMaskHost {
    /// Creates a host/client pair capturing the currently runnable automatic
    /// mask generators (`subject` and `sky`) from `host`.
    pub fn new(
        host: &ExtensionsHost,
        wake: Wake,
        progress: Arc<BatchProgress>,
    ) -> (Self, BatchMaskClient) {
        let mut offers = BTreeMap::new();
        for feature in [FEATURE_SUBJECT, FEATURE_SKY] {
            let resolved = host.mask_generator(feature, false).and_then(|offer| {
                if !offer.takes_none() {
                    return Err(format!("{} cannot run automatically", offer.name));
                }
                let ledger = host
                    .mask_ledger(&offer.extension)
                    .ok_or_else(|| format!("{} isn't loaded", offer.extension))?;
                Ok((offer, ledger))
            });
            offers.insert(feature, resolved);
        }
        let (tx, rx) = mpsc::channel();
        let host_side = Self {
            rx,
            progress,
            in_flight: None,
        };
        let client = BatchMaskClient {
            inner: Arc::new(ClientInner::Host(HostClient {
                offers,
                tx,
                wake,
                gate: Mutex::new(()),
                failed: Mutex::new(BTreeSet::new()),
                notes: Mutex::new(Vec::new()),
            })),
        };
        (host_side, client)
    }

    /// Forwards a queued batch mask request to `host`, or cancels an in-flight
    /// request if the batch was cancelled. Must be called before
    /// `host.active()` skips polling, because `rawmakase.ai-masks` is started
    /// on demand by its first `generate_mask` call.
    pub fn poll(&mut self, host: &mut ExtensionsHost) {
        if self.progress.cancelled() {
            self.cancel(host);
            while self.rx.try_recv().is_ok() {}
            return;
        }
        // Unblock the worker if the extension reloaded, stopped or dropped the
        // ticket without emitting an Outcome::Mask (e.g. developer folder reload).
        if let Some(flight) = &self.in_flight
            && (host.mask_lifecycle(&flight.extension) != flight.lifecycle
                || !host.mask_in_flight(&flight.extension, flight.ticket))
            && let Some(flight) = self.in_flight.take()
        {
            let _ = flight.reply.send(Err(RemoteError {
                code: ErrorCode::Cancelled,
                message: "the mask extension stopped".into(),
            }));
        }
        while self.in_flight.is_none() {
            let Ok(call) = self.rx.try_recv() else {
                break;
            };
            match host.generate_mask(&call.offer, call.params, call.buffers) {
                Ok(ticket) => {
                    let lifecycle = host.mask_lifecycle(&call.offer.extension);
                    self.in_flight = Some(InFlight {
                        extension: call.offer.extension,
                        ticket,
                        lifecycle,
                        reply: call.reply,
                    });
                }
                Err(why) => {
                    let _ = call.reply.send(Err(RemoteError {
                        code: ErrorCode::Unavailable,
                        message: why,
                    }));
                }
            }
        }
    }

    /// Routes an `Outcome::Mask` reply to the waiting batch worker if it owns
    /// `(extension, ticket)`. Returns `None` when consumed, or hands back
    /// `(result, buffers)` for the interactive selection tool otherwise.
    pub fn answer(
        &mut self,
        extension: &str,
        ticket: u64,
        result: Result<serde_json::Value, RemoteError>,
        buffers: Option<Returned>,
    ) -> Option<(Result<serde_json::Value, RemoteError>, Option<Returned>)> {
        let matches = self
            .in_flight
            .as_ref()
            .is_some_and(|f| f.extension == extension && f.ticket == ticket);
        if !matches {
            return Some((result, buffers));
        }
        if let Some(flight) = self.in_flight.take() {
            let parsed = result.and_then(|value| {
                let answer: MaskGenerated =
                    serde_json::from_value(value).map_err(|e| RemoteError {
                        code: ErrorCode::InvalidRequest,
                        message: format!("the extension's answer: {e}"),
                    })?;
                answer.validate().map_err(|e| RemoteError {
                    code: ErrorCode::InvalidRequest,
                    message: format!("the extension's answer: {}", e.message),
                })?;
                let buffers = buffers.ok_or_else(|| RemoteError {
                    code: ErrorCode::InvalidRequest,
                    message: "the extension answered without its coverage".into(),
                })?;
                Ok((answer, buffers))
            });
            let _ = flight.reply.send(parsed);
        }
        None
    }

    /// Cancels any in-flight mask request on `host` and unblocks the worker.
    pub fn cancel(&mut self, host: &mut ExtensionsHost) {
        if let Some(flight) = self.in_flight.take() {
            host.cancel_mask(&flight.extension, flight.ticket);
            drop(flight.reply);
        }
    }
}

/// Outcome of generating one automatic mask feature for a target photo.
pub(super) struct GeneratedMask {
    pub(super) raster: GeneratedRaster,
    /// Prepared bitmap kept batch-local until the edit referencing it is about
    /// to be saved, so unused or cancelled rasters never enter the global store.
    pub(super) asset: Option<mask_assets::Prepared>,
    /// Per-photo warning when generation failed on this target alone.
    pub(super) note: Option<String>,
}

impl GeneratedMask {
    fn unavailable(note: Option<String>) -> Self {
        Self {
            raster: GeneratedRaster::Unavailable,
            asset: None,
            note,
        }
    }
    fn empty() -> Self {
        Self {
            raster: GeneratedRaster::Empty,
            asset: None,
            note: None,
        }
    }
}

/// Worker-thread half of batch AI mask generation, passed to
/// [`super::synchronize_with`].
#[derive(Clone)]
pub struct BatchMaskClient {
    inner: Arc<ClientInner>,
}

enum ClientInner {
    Host(HostClient),
    #[cfg(test)]
    Fake(FakeFn),
}

#[cfg(test)]
type FakeFn = Box<
    dyn Fn(&'static str, &CameraImage, &Recipe, Cancel<'_>) -> Result<GeneratedMask> + Send + Sync,
>;

struct HostClient {
    offers: BTreeMap<&'static str, Result<(Offer, Ledger), String>>,
    tx: mpsc::Sender<BatchMaskCall>,
    wake: Wake,
    /// Serializes generation across parallel batch workers so at most one
    /// extension request and leased buffer pair are in flight at a time.
    gate: Mutex<()>,
    /// Features that already failed with a batch-wide condition (missing model,
    /// disabled extension, unavailable runtime) so remaining photos skip cleanly
    /// without repeating the same error.
    failed: Mutex<BTreeSet<&'static str>>,
    /// Batch-wide warnings (e.g. missing model pack) collected independently of
    /// whether the target photo that first hit them succeeds or fails to save.
    notes: Mutex<Vec<String>>,
}

impl BatchMaskClient {
    /// Whether `feature` has a runnable generator that has not already hit a
    /// batch-wide failure (missing model or unavailable runtime). Callers check
    /// this before decoding a target photo's RAW pixels.
    pub(super) fn can_try(&self, feature: &'static str) -> bool {
        match self.inner.as_ref() {
            ClientInner::Host(client) => {
                client.offers.get(feature).is_some_and(Result::is_ok)
                    && !client
                        .failed
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(feature)
            }
            #[cfg(test)]
            ClientInner::Fake(_) => true,
        }
    }

    /// Drains batch-wide generator warnings (such as missing model packs) so
    /// the batch reports them even if the photo that hit them failed to save.
    pub(super) fn take_notes(&self) -> Vec<String> {
        match self.inner.as_ref() {
            ClientInner::Host(client) => {
                std::mem::take(&mut *client.notes.lock().unwrap_or_else(|e| e.into_inner()))
            }
            #[cfg(test)]
            ClientInner::Fake(_) => Vec::new(),
        }
    }

    /// Generates an automatic mask raster for `feature` (`FEATURE_SUBJECT` or
    /// `FEATURE_SKY`) on `image`.
    pub(super) fn generate(
        &self,
        feature: &'static str,
        image: &CameraImage,
        recipe: &Recipe,
        cancel: Cancel<'_>,
    ) -> Result<GeneratedMask> {
        cancel.check("Batch cancelled")?;
        match self.inner.as_ref() {
            ClientInner::Host(client) => client.generate(feature, image, recipe, cancel),
            #[cfg(test)]
            ClientInner::Fake(f) => f(feature, image, recipe, cancel),
        }
    }

    /// Deterministic in-process mask generator for unit tests.
    #[cfg(test)]
    pub(super) fn fake(
        f: impl Fn(&'static str, &CameraImage, &Recipe, Cancel<'_>) -> Result<GeneratedMask>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(ClientInner::Fake(Box::new(f))),
        }
    }
}

fn feature_kind(feature: &'static str) -> &'static str {
    if feature == FEATURE_SKY {
        "Sky"
    } else {
        "Subject"
    }
}

impl HostClient {
    fn fail_feature(&self, feature: &'static str, note: String) -> GeneratedMask {
        let first = self
            .failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(feature);
        if first {
            self.notes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(note);
        }
        GeneratedMask::unavailable(None)
    }

    fn generate(
        &self,
        feature: &'static str,
        image: &CameraImage,
        recipe: &Recipe,
        cancel: Cancel<'_>,
    ) -> Result<GeneratedMask> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        cancel.check("Batch cancelled")?;
        if self
            .failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(feature)
        {
            return Ok(GeneratedMask::unavailable(None));
        }
        let (offer, ledger) = match self.offers.get(feature) {
            Some(Ok(pair)) => pair,
            Some(Err(why)) => return Ok(self.fail_feature(feature, why.clone())),
            None => return Ok(self.fail_feature(feature, format!("no generator for {feature}"))),
        };

        let rendered = match crate::develop::masks::selection_input(image, recipe, cancel) {
            Ok(rendered) => rendered,
            Err(e) => {
                cancel.check("Batch cancelled")?;
                return Ok(GeneratedMask::unavailable(Some(format!(
                    "could not render selection input: {e:#}"
                ))));
            }
        };
        let (width, height) = (rendered.width, rendered.height);
        let rgb = rendered.rgb8();
        let image_key = mask_generator::image_key(width, height, &rgb);
        let mut buffers = Buffers::new(ledger);
        let image_handle = match buffers.input(rgb.len() as u64, |bytes| {
            bytes.copy_from_slice(&rgb);
        }) {
            Ok(handle) => handle,
            Err(e) => {
                return Ok(GeneratedMask::unavailable(Some(e.message)));
            }
        };
        let coverage_handle = match buffers.output(u64::from(width) * u64::from(height)) {
            Ok(handle) => handle,
            Err(e) => {
                return Ok(GeneratedMask::unavailable(Some(e.message)));
            }
        };
        let long = image.width.max(image.height).max(1) as f32;
        let region = Region {
            space: Space::ImageFrame,
            rect: [0., 0., 1., 1.],
            scale: width.max(height) as f32 / long,
            overlap: 0,
        };
        let image_buf = Buffer {
            handle: image_handle,
            bytes: rgb.len() as u64,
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
            handle: coverage_handle,
            bytes: u64::from(width) * u64::from(height),
            stride: width,
            channels: 1,
            meaning: Meaning::Coverage,
            access: Access::Write,
            ..image_buf
        };
        let params = MaskGenerate {
            generator: offer.generator.clone(),
            input: None,
            image: image_buf,
            coverage,
            image_key,
            candidate: None,
            edge: None,
        };
        if let Err(e) = params.validate() {
            return Ok(GeneratedMask::unavailable(Some(e.message)));
        }

        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let asked = params.clone();
        if self
            .tx
            .send(BatchMaskCall {
                offer: offer.clone(),
                params,
                buffers,
                reply: reply_tx,
            })
            .is_err()
        {
            cancel.check("Batch cancelled")?;
            return Ok(GeneratedMask::unavailable(None));
        }
        (self.wake)();

        let reply = loop {
            match reply_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(reply) => break reply,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.is_cancelled() {
                        (self.wake)();
                        return Err(anyhow!("Batch cancelled"));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    cancel.check("Batch cancelled")?;
                    return Ok(GeneratedMask::unavailable(None));
                }
            }
        };

        let (answer, returned) = match reply {
            Ok(pair) => pair,
            Err(remote) => {
                let kind = feature_kind(feature);
                return match mask_generator::failure(remote) {
                    Failure::Cancelled => {
                        cancel.check("Batch cancelled")?;
                        Ok(GeneratedMask::unavailable(None))
                    }
                    Failure::NeedsSetup(_) => Ok(self.fail_feature(
                        feature,
                        format!(
                            "Select {kind} model isn't installed — open Masking to download it"
                        ),
                    )),
                    Failure::RuntimeUnavailable(msg) => Ok(self.fail_feature(feature, msg)),
                    Failure::NoSubject
                    | Failure::NoSky
                    | Failure::NothingFound
                    | Failure::NothingThere => Ok(GeneratedMask::empty()),
                    Failure::Failed(msg) => Ok(GeneratedMask::unavailable(Some(msg))),
                };
            }
        };

        let coverage = &asked.coverage;
        let data = match mask_generator::copy_out(
            returned.read(coverage.handle),
            coverage.width,
            coverage.height,
        ) {
            Ok(data) => data,
            Err(Failure::Failed(msg)) => {
                drop(returned);
                return Ok(GeneratedMask::unavailable(Some(msg)));
            }
            Err(_) => {
                drop(returned);
                return Ok(GeneratedMask::unavailable(None));
            }
        };
        drop(returned);
        cancel.check("Batch cancelled")?;

        if answer.empty.is_some() || data.iter().all(|v| *v == 0) {
            return Ok(GeneratedMask::empty());
        }

        let input = match mask_generator::input_identity(&asked, &answer.model_key) {
            Ok(input) => input,
            Err(Failure::Failed(msg)) => {
                return Ok(GeneratedMask::unavailable(Some(msg)));
            }
            Err(_) => return Ok(GeneratedMask::unavailable(None)),
        };
        let prepared = match mask_assets::prepare(Bitmap {
            width: coverage.width,
            height: coverage.height,
            channels: 1,
            depth: 1,
            data,
        }) {
            Ok(p) => p,
            Err(e) => return Ok(GeneratedMask::unavailable(Some(format!("{e:#}")))),
        };
        let id = prepared.id().to_string();
        Ok(GeneratedMask {
            raster: GeneratedRaster::Ready(BitmapMask {
                id,
                width: coverage.width,
                height: coverage.height,
                sampling: BITMAP_SAMPLING,
                source: Some(BitmapSource {
                    feature: offer.provenance.clone(),
                    model: answer.model,
                    input,
                }),
            }),
            asset: Some(prepared),
            note: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If an extension reloads or drops an in-flight ticket without emitting
    /// `Outcome::Mask`, `BatchMaskHost::poll` unblocks the waiting worker
    /// immediately rather than hanging until cancel.
    #[test]
    fn poll_unblocks_worker_when_extension_drops_ticket() {
        let mut ext_host = ExtensionsHost::inert();
        let progress = Arc::new(BatchProgress::new("Sync Settings", 1));
        let (mut mask_host, _client) = BatchMaskHost::new(&ext_host, Arc::new(|| {}), progress);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        mask_host.in_flight = Some(InFlight {
            extension: "rawmakase.ai-masks".into(),
            ticket: 42,
            lifecycle: Some(1),
            reply: reply_tx,
        });
        mask_host.poll(&mut ext_host);
        assert!(mask_host.in_flight.is_none());
        let err = reply_rx
            .try_recv()
            .expect("worker must be unblocked")
            .expect_err("expected cancelled error");
        assert_eq!(err.code, ErrorCode::Cancelled);
    }
}
