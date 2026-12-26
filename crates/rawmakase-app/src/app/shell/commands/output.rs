//! Bounded output jobs capture a recipe and its identity before leaving the UI
//! thread. Polling a job confirms the file was published, not just queued.
use super::types::{Error, Result};
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::export::{Replace, job};
use crate::export_settings::{
    CUSTOM_AMOUNT_MAX, CUSTOM_AMOUNT_MIN, CUSTOM_RADIUS_MAX, CUSTOM_RADIUS_MIN,
    CUSTOM_THRESHOLD_MAX, CUSTOM_THRESHOLD_MIN, ExportSettings, Fit, Format, OutputSharpening,
    SharpenMedia,
};
use rawmakase_cancel::Cancel;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    Completed,
    Failed,
}
#[derive(Debug, Clone, Serialize)]
pub struct OutputState {
    job_id: u64,
    status: Status,
    generation: u64,
    revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    progress: f32,
    notice: Option<String>,
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    measurement: Option<crate::rendered::Measurement>,
}
struct Job {
    state: Arc<Mutex<OutputState>>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[derive(Default)]
pub struct Outputs {
    next: u64,
    jobs: BTreeMap<u64, Job>,
}
impl Drop for Outputs {
    fn drop(&mut self) {
        self.cancel_all();
    }
}
impl Outputs {
    /// Whether job `id` has finished: completed, failed, or unknown.
    pub fn finished(&self, id: u64) -> bool {
        self.jobs.get(&id).is_none_or(|j| {
            j.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .status
                != Status::Running
        })
    }
    /// The jobs still running, cancelled or not.
    fn running(&self) -> impl Iterator<Item = &Job> {
        self.jobs.values().filter(|j| {
            j.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .status
                == Status::Running
        })
    }
    /// Whether any file-writing output job (`preview` or `export`, not an
    /// in-memory `measure` job) that has not been cancelled is still running.
    /// Used by the close guard so quitting does not prompt over a throwaway
    /// measurement; [`Self::stop`] still cancels and joins every job at exit.
    pub fn any_running(&self) -> bool {
        self.running().any(|job| {
            !job.cancel.load(Ordering::Relaxed)
                && job
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .path
                    .is_some()
        })
    }
    /// A job that stays running until cancelled, with no thread, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_running(&mut self) {
        self.next += 1;
        let state = OutputState {
            job_id: self.next,
            status: Status::Running,
            generation: 0,
            revision: 0,
            path: Some(PathBuf::new()),
            progress: 0.,
            notice: None,
            error: None,
            measurement: None,
        };
        self.jobs.insert(
            self.next,
            Job {
                state: Arc::new(Mutex::new(state)),
                cancel: Arc::default(),
                thread: None,
            },
        );
    }
    /// Cancels every job still running, after the stage it is in.
    pub fn cancel_all(&self) {
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
    /// Cancels every job still running, to wait for at exit.
    pub fn stop(&mut self) -> Vec<Stopping> {
        self.cancel_all();
        self.jobs
            .values_mut()
            .map(|job| Stopping::new(job.thread.take()))
            .collect()
    }
    pub fn state(&self, id: u64) -> Result<OutputState> {
        self.jobs
            .get(&id)
            .map(|j| {
                j.state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            })
            .ok_or_else(|| {
                Error::new(
                    "unknown_job",
                    "The output job does not exist or has expired",
                )
            })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        photo: job::Photo,
        path: PathBuf,
        fit: Option<Fit>,
        space: crate::color::OutputSpace,
        sdr_rendition: crate::model::hdr::SdrRenditionMode,
        quality: Option<u8>,
        ppi: Option<u32>,
        output_sharpening: Option<OutputSharpening>,
        // The editor's exports in flight, which its quit deletes what is left
        // of: this output's file is one of them while it is written.
        in_flight: crate::export::InFlight,
        generation: u64,
        revision: u64,
        wake: Wake,
    ) -> Result<OutputState> {
        if self.running().count() >= 2 {
            return Err(Error::new("busy", "Two output jobs are already running"));
        }
        let format = Format::from_path(&path).ok_or_else(|| {
            Error::new(
                "invalid_path",
                format!("Use a {} output path", Format::extensions_listed()),
            )
        })?;
        if !path.is_absolute() {
            return Err(Error::new("invalid_path", "Output path must be absolute"));
        }
        if path.exists() {
            return Err(Error::new(
                "already_exists",
                "Output already exists; choose a new path",
            ));
        }
        if !path.parent().is_some_and(|p| p.is_dir()) {
            return Err(Error::new(
                "invalid_path",
                "Output directory does not exist",
            ));
        }
        if quality.is_some() && !matches!(format, Format::Jpeg | Format::Jxl) {
            return Err(Error::new(
                "invalid_request",
                "quality is only valid for JPEG and JPEG XL outputs",
            ));
        }
        if let Some(quality) = quality
            && !(1..=100).contains(&quality)
        {
            return Err(Error::new(
                "invalid_request",
                "quality must be an integer from 1 to 100",
            ));
        }
        if let Some(ppi) = ppi
            && !(1..=10_000).contains(&ppi)
        {
            return Err(Error::new(
                "invalid_request",
                "ppi must be an integer from 1 to 10000",
            ));
        }
        if let Some(sharpen) = output_sharpening
            && sharpen.enabled
            && sharpen.media == SharpenMedia::Custom
        {
            if !sharpen.custom_amount.is_finite()
                || !(CUSTOM_AMOUNT_MIN..=CUSTOM_AMOUNT_MAX).contains(&sharpen.custom_amount)
            {
                return Err(Error::new(
                    "invalid_request",
                    format!(
                        "custom_amount must be a number from {CUSTOM_AMOUNT_MIN} to {CUSTOM_AMOUNT_MAX}"
                    ),
                ));
            }
            if !sharpen.custom_radius.is_finite()
                || !(CUSTOM_RADIUS_MIN..=CUSTOM_RADIUS_MAX).contains(&sharpen.custom_radius)
            {
                return Err(Error::new(
                    "invalid_request",
                    format!(
                        "custom_radius must be a number from {CUSTOM_RADIUS_MIN} to {CUSTOM_RADIUS_MAX}"
                    ),
                ));
            }
            if !sharpen.custom_threshold.is_finite()
                || !(CUSTOM_THRESHOLD_MIN..=CUSTOM_THRESHOLD_MAX)
                    .contains(&sharpen.custom_threshold)
            {
                return Err(Error::new(
                    "invalid_request",
                    format!(
                        "custom_threshold must be a number from {CUSTOM_THRESHOLD_MIN} to {CUSTOM_THRESHOLD_MAX}"
                    ),
                ));
            }
        }
        let defaults = ExportSettings::default();
        let mut settings = ExportSettings {
            format,
            quality: quality.unwrap_or(defaults.quality),
            resize: fit.is_some(),
            fit: fit.unwrap_or(defaults.fit),
            ppi: ppi.unwrap_or(defaults.ppi),
            output_sharpening: output_sharpening.unwrap_or(defaults.output_sharpening),
            ..defaults
        };
        settings.choose_color_space(space);
        settings.choose_sdr_rendition(Some(sdr_rendition));
        // Refuse an incompatible color space, invalid fit/ppi dimensions,
        // derived resize edge above MAX_EDGE, or invalid output sharpening
        // options now, before starting a job.
        job::check(&photo.recipe, &settings, &path)
            .map_err(|e| Error::new("invalid_request", e.to_string()))?;
        let (width, height) = if photo.image.fast
            && photo.image.metadata.width > 0
            && photo.image.metadata.height > 0
        {
            let g = crate::develop::Geometry::for_metadata(
                &photo.image.metadata,
                &photo.recipe.as_rendered(),
            );
            (g.width, g.height)
        } else {
            crate::develop::quality::rendered_size(&photo.image, &photo.recipe, 0)
                .map_err(|e| Error::new("invalid_request", e.to_string()))?
        };
        settings
            .checked_max_edge_for(width, height)
            .map_err(|e| Error::new("invalid_request", e.to_string()))?;
        self.evict_finished();
        self.next += 1;
        let id = self.next;
        let initial = OutputState {
            job_id: id,
            status: Status::Running,
            generation,
            revision,
            path: Some(path.clone()),
            progress: 0.,
            notice: None,
            error: None,
            measurement: None,
        };
        let state = Arc::new(Mutex::new(initial.clone()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (report, stop) = (state.clone(), cancel.clone());
        let thread = std::thread::Builder::new()
            .name("control-output".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    job::run(
                        photo,
                        &settings,
                        &path,
                        Replace::NoClobber,
                        Some(&in_flight),
                        Cancel::new(&stop),
                        |p| {
                            report
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .progress = p;
                        },
                    )
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Output rendering failed unexpectedly")));
                let mut report = report
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match result {
                    Ok(notice) => {
                        report.status = Status::Completed;
                        report.notice = notice.text();
                        report.progress = 1.;
                    }
                    Err(e) => {
                        report.status = Status::Failed;
                        report.error = Some(format!("{e:#}"));
                    }
                }
                wake();
            })
            .map_err(|e| Error::new("start_failed", e.to_string()))?;
        self.jobs.insert(
            id,
            Job {
                state,
                cancel,
                thread: Some(thread),
            },
        );
        Ok(initial)
    }

    fn evict_finished(&mut self) {
        while self.jobs.len() >= 32 {
            let old = self
                .jobs
                .iter()
                .find(|(_, j)| {
                    j.state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .status
                        != Status::Running
                })
                .map(|(id, _)| *id);
            if let Some(id) = old {
                self.jobs.remove(&id);
            } else {
                break;
            }
        }
    }

    /// Starts an in-memory tone and color measurement job over a captured
    /// [`job::Photo`], writing no files.
    #[allow(clippy::too_many_arguments)]
    pub fn start_measure(
        &mut self,
        photo: job::Photo,
        options: crate::rendered::MeasureOptions,
        upgrade_draft: bool,
        sdr_rendition: crate::model::hdr::SdrRenditionMode,
        generation: u64,
        revision: u64,
        wake: Wake,
    ) -> Result<OutputState> {
        if self.running().count() >= 2 {
            return Err(Error::new("busy", "Two output jobs are already running"));
        }
        self.evict_finished();
        self.next += 1;
        let id = self.next;
        let initial = OutputState {
            job_id: id,
            status: Status::Running,
            generation,
            revision,
            path: None,
            progress: 0.,
            notice: None,
            error: None,
            measurement: None,
        };
        let state = Arc::new(Mutex::new(initial.clone()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (report, stop) = (state.clone(), cancel.clone());
        let thread = std::thread::Builder::new()
            .name("control-measure".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let rendered = job::render_for_measure(
                        &photo,
                        options.max_edge,
                        options.full,
                        upgrade_draft,
                        options.space.render_space(),
                        sdr_rendition,
                        Cancel::new(&stop),
                        |p| {
                            report
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .progress = p;
                        },
                    )?;
                    let source = if rendered.is_full {
                        crate::rendered::MeasureSource::Full
                    } else {
                        crate::rendered::MeasureSource::Preview
                    };
                    let measurement = crate::rendered::measure_rendered(
                        rendered.image.width(),
                        rendered.image.height(),
                        rendered.image.pixels(),
                        rendered.full_size,
                        source,
                        options.space,
                        options.histogram,
                        &options.regions,
                    );
                    let notes: Vec<String> = rendered
                        .sdr_fallback
                        .as_deref()
                        .map(job::sdr_fallback_note)
                        .into_iter()
                        .chain(rendered.filter_notices.iter().map(|n| n.message.clone()))
                        .collect();
                    let notice = (!notes.is_empty()).then(|| notes.join("; "));
                    Ok::<_, anyhow::Error>((measurement, notice))
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Measurement failed unexpectedly")));
                let mut report = report
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match result {
                    Ok((measurement, notice)) => {
                        report.status = Status::Completed;
                        report.notice = notice;
                        report.measurement = Some(measurement);
                        report.progress = 1.;
                    }
                    Err(e) => {
                        report.status = Status::Failed;
                        report.error = Some(format!("{e:#}"));
                    }
                }
                wake();
            })
            .map_err(|e| Error::new("start_failed", e.to_string()))?;
        self.jobs.insert(
            id,
            Job {
                state,
                cancel,
                thread: Some(thread),
            },
        );
        Ok(initial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_measure_jobs_do_not_trigger_close_guard_but_are_cancelled_on_stop() {
        let mut outputs = Outputs::default();
        let cancel = Arc::new(AtomicBool::new(false));
        outputs.next = 1;
        outputs.jobs.insert(
            1,
            Job {
                state: Arc::new(Mutex::new(OutputState {
                    job_id: 1,
                    status: Status::Running,
                    generation: 1,
                    revision: 1,
                    path: None,
                    progress: 0.,
                    notice: None,
                    error: None,
                    measurement: None,
                })),
                cancel: cancel.clone(),
                thread: None,
            },
        );
        assert!(
            !outputs.any_running(),
            "in-memory measurement jobs must not trigger the file-output close guard"
        );
        outputs.hold_running();
        assert!(
            outputs.any_running(),
            "file-writing output jobs must still trigger the close guard"
        );
        let _ = outputs.stop();
        assert!(
            cancel.load(Ordering::Relaxed),
            "stop() must still cancel running measurement jobs on exit"
        );
    }
}
