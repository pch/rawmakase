//! The update notice: a small card under the toolbar when a newer release
//! is out, and the About rows in Preferences. fastframe-update does the
//! work on a thread of its own (`crate::updates`); this is what the user sees.
use crate::app::shell::host::Wake;
use crate::updates::{INTERVAL, Launch, Prepared, Release, Unsupported, Updater};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Launch settles before the first check.
const FIRST_CHECK: Duration = Duration::from_secs(5);

pub(super) enum Request {
    Check { manual: bool },
    Download { generation: u64, release: Release },
    Install { generation: u64 },
}
pub(super) enum Reply {
    Checked {
        found: Result<Option<Release>, String>,
        installable: Result<(), Unsupported>,
        manual: bool,
    },
    Progress {
        generation: u64,
        received: u64,
        total: u64,
    },
    Downloaded {
        generation: u64,
        result: Result<(), String>,
    },
    Installing {
        generation: u64,
        result: Result<(), String>,
    },
}

/// Where a release is on its way to being installed.
#[derive(Default)]
pub(super) enum Download {
    #[default]
    Idle,
    Downloading(u64, u64),
    Ready,
    Installing,
    Failed(String),
}

#[derive(Default)]
pub(in crate::app) struct Updates {
    /// None in isolated tests, which never reach the network.
    pub(super) requests: Option<Sender<Request>>,
    pub(super) replies: Option<Receiver<Reply>>,
    pub(super) automatic_flag: Arc<AtomicBool>,
    pub(in crate::app) automatic: bool,
    pub(in crate::app) skipped: Option<String>,
    pub(super) available: Option<Release>,
    /// Why this copy cannot replace itself, e.g. a package manager owns it.
    pub(super) unsupported: Option<Unsupported>,
    pub(super) download: Download,
    /// Monotonic generation of the active download/install cycle, bumped on
    /// every new download or available-release change so stale replies from an
    /// earlier release cannot apply to a newer one.
    pub(super) download_generation: u64,
    /// Closed for this launch; a newer release shows it again.
    pub(super) dismissed: bool,
    /// Check Now: None until pressed, then the check's result.
    pub(super) manual: Option<Option<Result<(), String>>>,
    /// Acknowledged after the first frame, so the helper keeps the update.
    pub(super) receipt: Option<fastframe_update::Receipt>,
}
impl Updates {
    pub(in crate::app) fn new(
        session: &crate::app::preferences::session::Session,
        wake: Option<Wake>,
    ) -> Self {
        let automatic = !session.no_update_checks;
        let mut updates = Self {
            automatic,
            automatic_flag: Arc::new(AtomicBool::new(automatic)),
            skipped: session.skipped_version.clone(),
            ..Default::default()
        };
        if let Some(wake) = wake {
            let (requests, incoming) = mpsc::channel();
            let (outgoing, replies) = mpsc::channel();
            let enabled = updates.automatic_flag.clone();
            std::thread::Builder::new()
                .name("updates".into())
                .spawn(move || worker(crate::updates::updater(), incoming, outgoing, enabled, wake))
                .ok();
            updates.requests = Some(requests);
            updates.replies = Some(replies);
        }
        updates
    }
    /// Takes what the update helper left for this launch: a receipt to
    /// acknowledge, or why it restored the previous version.
    pub(in crate::app) fn launched(
        &mut self,
        launch: Launch,
        messages: &mut crate::app::shell::messages_state::Messages,
    ) {
        self.receipt = launch.receipt;
        if let Some(error) = launch.error {
            messages.fail(error);
        }
    }
    /// Drops the update checker's channels at exit. It ends after the request it is
    /// working on; a download cannot be cancelled, so it is not waited for.
    pub(in crate::app) fn close(&mut self) {
        self.requests = None;
        self.replies = None;
    }
    /// Asks the checker; with its thread gone, what was asked ends now.
    pub(super) fn send(&mut self, request: Request) {
        if let Some(requests) = &self.requests
            && requests.send(request).is_err()
        {
            self.checker_gone();
        }
    }
    /// The checker's thread ended (a panic, or it never started): a check or
    /// download waiting on it fails with why, rather than showing as running
    /// for good.
    pub(super) fn checker_gone(&mut self) {
        const GONE: &str = "the update checker stopped; restart RAWmakase to check again";
        if matches!(self.manual, Some(None)) {
            self.manual = Some(Some(Err(GONE.into())));
        }
        if matches!(
            self.download,
            Download::Downloading(..) | Download::Installing
        ) {
            self.download = Download::Failed(GONE.into());
        }
    }
}

/// Checks at launch, hourly while enabled and on request; downloads and
/// hands off when asked. The prepared update never leaves this thread.
fn worker(
    updater: Updater,
    incoming: Receiver<Request>,
    outgoing: Sender<Reply>,
    enabled: Arc<AtomicBool>,
    wake: Wake,
) {
    let reply = |reply| {
        let sent = outgoing.send(reply).is_ok();
        wake();
        sent
    };
    let mut next = Instant::now() + FIRST_CHECK;
    let mut prepared: Option<(u64, Prepared)> = None;
    loop {
        let request = match incoming.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => {
                next = Instant::now() + INTERVAL;
                if !enabled.load(Ordering::Relaxed) {
                    continue;
                }
                Request::Check { manual: false }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let sent = match request {
            Request::Check { manual } => reply(Reply::Checked {
                found: updater.check().map_err(|e| format!("{e:#}")),
                installable: updater.installation().map(|_| ()),
                manual,
            }),
            Request::Download {
                generation,
                release,
            } => {
                prepared = None;
                let result = updater.download(&release, |received, total| {
                    reply(Reply::Progress {
                        generation,
                        received,
                        total,
                    });
                });
                let result = result.map(|p| prepared = Some((generation, p)));
                reply(Reply::Downloaded {
                    generation,
                    result: result.map_err(|e| format!("{e:#}")),
                })
            }
            Request::Install { generation } => {
                let result = match prepared.take().filter(|(g, _)| *g == generation) {
                    Some((_, p)) => updater.handoff(p, Vec::new()),
                    None => Err(anyhow::anyhow!("The update is no longer ready")),
                };
                reply(Reply::Installing {
                    generation,
                    result: result.map_err(|e| format!("{e:#}")),
                })
            }
        };
        if !sent {
            return;
        }
    }
}

