//! `rawmakase-cli worker`: render jobs as JSON lines on stdin, one
//! [`JobReport`] per line on stdout, for queue consumers that pipe work in.
//!
//! Each input line is a [`RenderRequest`], or `{"cancel": "<id>"}` to cancel
//! the admitted job with that `id`. Jobs run concurrently, up to the server's
//! workers, so reports come back in the order jobs end; give each request an
//! `id` to match them. A line that is not a request is answered with an
//! `invalid_request` report at once. At end of input the command stops
//! reading and waits for admitted jobs to report.
use super::{JobServer, bad_request};
use crate::captured_job::{JobReport, RenderRequest};
use anyhow::Result;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// A cancel line.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelLine {
    cancel: String,
}

/// The cancel flags of running jobs that have an `id`.
type Running = Arc<Mutex<HashMap<String, Vec<Arc<AtomicBool>>>>>;

/// Reads requests from `input` until it ends or `stop` is set, and runs them
/// on `server`, each on its own thread, writing their reports to `output`.
/// Returns as soon as it stops reading: the caller waits for the admitted
/// jobs ([`JobServer::wait_idle`], or [`JobServer::shutdown`] on a signal).
pub fn run<R, W>(input: R, output: W, server: &JobServer, stop: &AtomicBool) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let output = Arc::new(Mutex::new(output));
    let running: Running = Arc::default();
    // Read on its own thread so a stop signal is seen while stdin is idle.
    // Each line goes over as bytes: one that is not UTF-8 is answered, not
    // allowed to end the worker.
    let (lines_tx, lines_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let mut input = input;
    std::thread::Builder::new()
        .name("rawmakase-worker-stdin".into())
        .spawn(move || {
            loop {
                let mut line = Vec::new();
                match input.read_until(b'\n', &mut line) {
                    Ok(0) => return,
                    Ok(_) => {
                        if lines_tx.send(line).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        eprintln!("rawmakase-cli worker: reading stdin failed: {e}");
                        return;
                    }
                }
            }
        })?;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let line = match lines_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(line) => line,
                Err(_) => {
                    write_report(&output, &bad_request("line is not UTF-8"));
                    continue;
                }
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(CancelLine { cancel }) = serde_json::from_str::<CancelLine>(&line) {
            let running = running.lock().unwrap_or_else(PoisonError::into_inner);
            for flag in running.get(&cancel).into_iter().flatten() {
                flag.store(true, Ordering::Relaxed);
            }
            continue;
        }
        let request: RenderRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                write_report(
                    &output,
                    &bad_request(&format!("line is not a render job: {e}")),
                );
                continue;
            }
        };
        let admission = match server.admit(request.id.clone()) {
            Ok(a) => a,
            Err(report) => {
                write_report(&output, &report);
                continue;
            }
        };
        if let Some(id) = &request.id {
            running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(id.clone())
                .or_default()
                .push(Arc::clone(admission.cancel_flag()));
        }
        let id = request.id.clone();
        let flag = Arc::clone(admission.cancel_flag());
        let job_output = Arc::clone(&output);
        let job_running = Arc::clone(&running);
        let spawned = std::thread::Builder::new()
            .name("rawmakase-worker-job".into())
            .spawn(move || {
                let report = admission.run(&request);
                if let Some(id) = &request.id {
                    let mut running = job_running.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(flags) = running.get_mut(id) {
                        flags.retain(|f| !Arc::ptr_eq(f, admission.cancel_flag()));
                        if flags.is_empty() {
                            running.remove(id);
                        }
                    }
                }
                write_report(&job_output, &report);
                drop(admission);
            });
        // The thread could not start: its admission was dropped with the
        // closure, so the job is answered here and nothing is left admitted.
        if let Err(e) = spawned {
            if let Some(id) = &id {
                let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(flags) = running.get_mut(id) {
                    flags.retain(|f| !Arc::ptr_eq(f, &flag));
                    if flags.is_empty() {
                        running.remove(id);
                    }
                }
            }
            let mut report = bad_request(&format!("could not start the job: {e}"));
            report.id = id;
            report.error_code = Some("capture_failed".into());
            write_report(&output, &report);
        }
    }
    Ok(())
}

/// Writes one report line. A failed write (stdout closed) is noted on stderr
/// and otherwise ignored: it must not stop the worker before its jobs end.
fn write_report<W: Write>(output: &Mutex<W>, report: &JobReport) {
    let mut line = serde_json::to_vec(report).unwrap_or_default();
    line.push(b'\n');
    let mut out = output.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(e) = out.write_all(&line).and_then(|()| out.flush()) {
        eprintln!("rawmakase-cli worker: writing a report failed: {e}");
    }
}
