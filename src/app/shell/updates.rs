//! The update notice: a small card under the toolbar when a newer release
//! is out, and the About rows in Preferences. fastframe-update does the
//! work on a thread of its own (`crate::updates`); this is what the user sees.
use crate::app::Editor;
use crate::app::ui::design::{self, Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{modal_frame, primary_button};
use crate::updates::{INTERVAL, Launch, Prepared, Release, Unsupported, Updater};
use eframe::egui::{self, Color32, Sense, Vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Launch settles before the first check.
const FIRST_CHECK: Duration = Duration::from_secs(5);
const WIDTH: f32 = 300.;

enum Request {
    Check { manual: bool },
    Download { generation: u64, release: Release },
    Install { generation: u64 },
}
enum Reply {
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
enum Download {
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
    requests: Option<Sender<Request>>,
    replies: Option<Receiver<Reply>>,
    automatic_flag: Arc<AtomicBool>,
    pub(in crate::app) automatic: bool,
    pub(in crate::app) skipped: Option<String>,
    available: Option<Release>,
    /// Why this copy cannot replace itself, e.g. a package manager owns it.
    unsupported: Option<Unsupported>,
    download: Download,
    /// Monotonic generation of the active download/install cycle, bumped on
    /// every new download or available-release change so stale replies from an
    /// earlier release cannot apply to a newer one.
    download_generation: u64,
    /// Closed for this launch; a newer release shows it again.
    dismissed: bool,
    /// Check Now: None until pressed, then the check's result.
    manual: Option<Option<Result<(), String>>>,
    /// Acknowledged after the first frame, so the helper keeps the update.
    receipt: Option<fastframe_update::Receipt>,
}
impl Updates {
    pub(in crate::app) fn new(
        session: &crate::app::preferences::session::Session,
        ctx: Option<&egui::Context>,
    ) -> Self {
        let automatic = !session.no_update_checks;
        let mut updates = Self {
            automatic,
            automatic_flag: Arc::new(AtomicBool::new(automatic)),
            skipped: session.skipped_version.clone(),
            ..Default::default()
        };
        if let Some(ctx) = ctx {
            let (requests, incoming) = mpsc::channel();
            let (outgoing, replies) = mpsc::channel();
            let enabled = updates.automatic_flag.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("updates".into())
                .spawn(move || worker(crate::updates::updater(), incoming, outgoing, enabled, ctx))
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
        messages: &mut crate::app::shell::messages::Messages,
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
    fn send(&mut self, request: Request) {
        if let Some(requests) = &self.requests
            && requests.send(request).is_err()
        {
            self.checker_gone();
        }
    }
    /// The checker's thread ended (a panic, or it never started): a check or
    /// download waiting on it fails with why, rather than showing as running
    /// for good.
    fn checker_gone(&mut self) {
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
    ctx: egui::Context,
) {
    let reply = |reply| {
        let sent = outgoing.send(reply).is_ok();
        ctx.request_repaint();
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

enum Action {
    Dismiss,
    OpenPage,
    Download,
    Install,
    Skip,
}

impl Editor {
    /// Acknowledges a pending update receipt once the window has actually been
    /// drawn; kept strictly view-driven.
    pub(in crate::app) fn acknowledge_update_receipt(&mut self) {
        if let Some(receipt) = self.updates.receipt.take() {
            // The window is up, so the helper keeps the new version.
            std::thread::spawn(move || {
                let _ = receipt.acknowledge();
            });
        }
    }

    /// Polls replies from the background update checker/downloader.
    pub(in crate::app) fn poll_update_replies(&mut self) {
        let updates = &mut self.updates;
        let Some(replies) = &updates.replies else {
            return;
        };
        let mut install = false;
        loop {
            let reply = match replies.try_recv() {
                Ok(reply) => reply,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    updates.checker_gone();
                    break;
                }
            };
            match reply {
                Reply::Checked {
                    found,
                    installable,
                    manual,
                } => {
                    match &found {
                        Ok(Some(release)) => {
                            if updates.available.as_ref() != Some(release) {
                                updates.download_generation =
                                    updates.download_generation.wrapping_add(1);
                                updates.dismissed = false;
                                updates.download = Download::Idle;
                            }
                            updates.available = Some(release.clone());
                        }
                        Ok(None) => {
                            if updates.available.is_some() {
                                updates.download_generation =
                                    updates.download_generation.wrapping_add(1);
                                updates.download = Download::Idle;
                            }
                            updates.available = None;
                        }
                        // Offline or GitHub unreachable: keep what we knew.
                        Err(_) => {}
                    }
                    updates.unsupported = installable.err();
                    if manual {
                        updates.manual = Some(Some(found.map(|_| ())));
                    }
                }
                Reply::Progress {
                    generation,
                    received,
                    total,
                } => {
                    if generation == updates.download_generation {
                        updates.download = Download::Downloading(received, total);
                    }
                }
                Reply::Downloaded { generation, result } => {
                    if generation == updates.download_generation {
                        updates.download = match result {
                            Ok(()) => Download::Ready,
                            Err(e) => Download::Failed(e),
                        };
                    }
                }
                // A successful handoff already started the update helper waiting
                // for this process to exit; honour it even if a concurrent
                // check bumped the generation meanwhile.
                Reply::Installing { result: Ok(()), .. } => install = true,
                Reply::Installing {
                    generation,
                    result: Err(e),
                } => {
                    if generation == updates.download_generation {
                        updates.download = Download::Failed(e);
                    }
                }
            }
        }
        if install {
            // The helper waits for this process to exit, then installs and
            // relaunches. Quitting goes through the usual close, which saves;
            // Restart to Update was the answer, so Ask before quitting doesn't ask.
            self.core.close.confirm_for_restart();
            self.core.close.request_host_close();
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn poll_updates(&mut self, _ctx: &egui::Context) {
        self.acknowledge_update_receipt();
        self.poll_update_replies();
    }

    /// Lightroom-style notice under the toolbar on the right, over the panels
    /// so the layout never moves. Hidden behind modal windows and first-run
    /// setup.
    pub(in crate::app) fn update_notice(&mut self, ctx: &egui::Context, modal: bool) {
        let palette = theme::palette(ctx);
        let updates = &self.updates;
        let Some(release) = updates.available.clone() else {
            return;
        };
        if updates.dismissed
            || updates.skipped.as_deref() == Some(release.version.as_str())
            || modal
            || self.onboarding.visible
        {
            return;
        }
        let mut action = None;
        egui::Area::new(egui::Id::new("update-notice"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-16., 112.))
            .show(ctx, |ui| {
                modal_frame(&palette)
                    .inner_margin(design::margin_same(space::XL))
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(110),
                    })
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.spacing_mut().item_spacing = Vec2::new(space::M, space::S);
                        action = notice_contents(ui, updates, &release);
                    });
            });
        match action {
            Some(Action::Dismiss) => self.updates.dismissed = true,
            Some(Action::OpenPage) => {
                let _ = crate::platform::web::open(&release.url);
                self.updates.dismissed = true;
            }
            Some(Action::Download) => self.download_update(release),
            Some(Action::Install) => self.install_update(),
            Some(Action::Skip) => {
                self.updates.skipped = Some(release.version);
                let _ = self.save_session();
            }
            None => {}
        }
    }

    fn download_update(&mut self, release: Release) {
        self.updates.download_generation = self.updates.download_generation.wrapping_add(1);
        let generation = self.updates.download_generation;
        self.updates.download = Download::Downloading(0, 0);
        self.updates.send(Request::Download {
            generation,
            release,
        });
    }

    fn install_update(&mut self) {
        if self.exporting() {
            self.core.messages.warn("Finish exporting before updating");
            return;
        }
        if self.core.activity.is_syncing() {
            self.core
                .messages
                .warn("Wait for Sync Settings to finish before updating");
            return;
        }
        if self.core.activity.is_changing_files() {
            self.core
                .messages
                .warn("Wait for the file operation to finish before updating");
            return;
        }
        // Edits are saved before the app quits for the helper.
        if !self.flush() {
            return;
        }
        let generation = self.updates.download_generation;
        self.updates.download = Download::Installing;
        self.updates.send(Request::Install { generation });
    }

    /// The version row's controls in Preferences > General: Check Now and
    /// what it found, or the update itself.
    pub(in crate::app) fn update_status(&mut self, ui: &mut egui::Ui) {
        if self.updates.requests.is_none() {
            return;
        }
        if let Some(release) = self.updates.available.clone() {
            if ui
                .button(format!("Update to {}", release.version))
                .clicked()
            {
                if self.updates.unsupported.is_some() {
                    let _ = crate::platform::web::open(&release.url);
                } else {
                    // The notice carries the progress; show it again.
                    self.updates.dismissed = false;
                    self.updates.skipped = None;
                    self.preferences.open = false;
                    if matches!(self.updates.download, Download::Idle | Download::Failed(_)) {
                        self.download_update(release);
                    }
                }
            }
            return;
        }
        let updates = &mut self.updates;
        let checking = matches!(updates.manual, Some(None));
        if ui
            .add_enabled(!checking, egui::Button::new("Check Now"))
            .clicked()
        {
            updates.manual = Some(None);
            updates.send(Request::Check { manual: true });
        }
        match &updates.manual {
            Some(None) => {
                crate::app::ui::widgets::spinner(ui, 12.);
                note(ui, "Checking…");
            }
            Some(Some(Ok(()))) => {
                note(ui, "RAWmakase is up to date.");
            }
            Some(Some(Err(error))) => {
                note(ui, "Couldn’t reach GitHub.").on_hover_text(error);
            }
            None => {}
        }
    }

    pub(in crate::app) fn automatic_updates_checkbox(&mut self, ui: &mut egui::Ui) {
        let updates = &mut self.updates;
        if ui
            .checkbox(&mut updates.automatic, "Check for updates automatically")
            .changed()
        {
            updates
                .automatic_flag
                .store(updates.automatic, Ordering::Relaxed);
            if updates.automatic {
                updates.send(Request::Check { manual: false });
            }
            let _ = self.save_session();
        }
    }
}

/// The notice's text and buttons for where the update is.
fn notice_contents(ui: &mut egui::Ui, updates: &Updates, release: &Release) -> Option<Action> {
    let palette = theme::palette(ui.ctx());
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Update available")
                .size(text::LARGE)
                .color(palette.tone(Tone::STRONG)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if close_button(ui).on_hover_text("Remind me later").clicked() {
                action = Some(Action::Dismiss);
            }
        });
    });
    note(
        ui,
        &format!(
            "RAWmakase {} is available. You have {}.",
            release.version,
            crate::updates::config().current_version
        ),
    );
    ui.add_space(space::S);
    ui.spacing_mut().button_padding = Vec2::new(space::L, space::S);
    match &updates.download {
        Download::Downloading(received, total) => {
            let progress = if *total > 0 {
                *received as f32 / *total as f32
            } else {
                0.
            };
            ui.add(
                egui::ProgressBar::new(progress)
                    .desired_height(6.)
                    .fill(palette.accent()),
            );
            note(ui, "Downloading…");
        }
        Download::Ready => {
            note(ui, "Ready to install. RAWmakase restarts to finish.");
            if primary_button(ui, "Restart to Update").clicked() {
                action = Some(Action::Install);
            }
        }
        Download::Installing => {
            ui.horizontal(|ui| {
                crate::app::ui::widgets::spinner(ui, 12.);
                note(ui, "Preparing to restart…");
            });
        }
        Download::Idle | Download::Failed(_) => {
            let failed = matches!(updates.download, Download::Failed(_));
            if let Download::Failed(error) = &updates.download {
                ui.label(
                    egui::RichText::new(error)
                        .size(text::LABEL)
                        .color(palette.danger()),
                );
            }
            if let Some(reason) = &updates.unsupported {
                note(ui, &reason.to_string());
            }
            ui.horizontal(|ui| {
                let (label, pressed) = match (&updates.unsupported, failed) {
                    (Some(_), _) => ("Download", Action::OpenPage),
                    (None, true) => ("Try Again", Action::Download),
                    (None, false) => ("Update", Action::Download),
                };
                if primary_button(ui, label).clicked() {
                    action = Some(pressed);
                }
                let skip = egui::Button::new("Skip This Version").min_size(Vec2::new(0., 30.));
                if ui.add(skip).clicked() {
                    action = Some(Action::Skip);
                }
            });
        }
    }
    action
}

fn note(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(theme::palette(ui.ctx()).tone(Tone::SECONDARY)),
        )
        .wrap(),
    )
}

/// An unframed ×.
fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(Tone::OUTLINE));
    }
    let color = palette.tone(if response.hovered() {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    });
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Close,
        rect.center(),
        14.,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checker's thread gone (a panic, or it never started): what waits
    /// on it ends with why, rather than "Checking…" or a progress bar for
    /// good, and asking again answers at once.
    #[test]
    fn a_checker_that_is_gone_ends_what_waits_on_it() {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let (requests, incoming) = mpsc::channel();
        let (outgoing, replies) = mpsc::channel::<Reply>();
        drop((incoming, outgoing));
        e.updates.requests = Some(requests);
        e.updates.replies = Some(replies);
        e.updates.manual = Some(None);
        e.updates.download = Download::Downloading(10, 100);
        e.poll_updates(&ctx);
        assert!(
            matches!(e.updates.manual, Some(Some(Err(_)))),
            "still checking"
        );
        assert!(matches!(e.updates.download, Download::Failed(_)));
        e.updates.manual = Some(None);
        e.updates.send(Request::Check { manual: true });
        e.poll_updates(&ctx);
        assert!(matches!(e.updates.manual, Some(Some(Err(_)))));
    }

    #[test]
    fn tick_gates_update_reply_polling_on_host_visible() {
        use crate::app::shell::host::HostState;
        use std::time::Instant;

        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let t0 = Instant::now();
        let (tx, rx) = mpsc::channel();
        e.updates.replies = Some(rx);
        tx.send(Reply::Progress {
            generation: e.updates.download_generation,
            received: 10,
            total: 100,
        })
        .unwrap();

        e.tick(HostState::occluded(t0));
        assert!(
            matches!(e.updates.download, Download::Idle),
            "occluded tick must not run visible-only update reply polling"
        );

        e.tick(HostState::visible_at(t0));
        assert!(
            matches!(e.updates.download, Download::Downloading(10, 100)),
            "visible tick must drain update replies"
        );
    }

    #[test]
    fn stale_download_replies_after_newer_release_check_are_ignored() {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let (requests, incoming) = mpsc::channel();
        let (outgoing, replies) = mpsc::channel();
        e.updates.requests = Some(requests);
        e.updates.replies = Some(replies);

        let v2 = Release {
            version: "0.12.0".into(),
            url: "https://example.test/v0.12.0".into(),
            published_at: None,
        };
        let v3 = Release {
            version: "0.13.0".into(),
            url: "https://example.test/v0.13.0".into(),
            published_at: None,
        };

        e.updates.available = Some(v2.clone());
        e.download_update(v2);
        let Request::Download {
            generation: v2_gen, ..
        } = incoming.try_recv().unwrap()
        else {
            panic!("expected Request::Download");
        };

        // A newer release arrives while v2 is still downloading.
        outgoing
            .send(Reply::Checked {
                found: Ok(Some(v3.clone())),
                installable: Ok(()),
                manual: false,
            })
            .unwrap();
        // Late replies from v2's in-flight download then arrive.
        outgoing
            .send(Reply::Progress {
                generation: v2_gen,
                received: 50,
                total: 100,
            })
            .unwrap();
        outgoing
            .send(Reply::Downloaded {
                generation: v2_gen,
                result: Ok(()),
            })
            .unwrap();

        e.poll_updates(&ctx);
        assert_eq!(e.updates.available, Some(v3));
        assert!(
            matches!(e.updates.download, Download::Idle),
            "stale replies from v2 must not mark v3 Ready"
        );

        // Checking and finding no update clears any pending download state too.
        e.download_update(e.updates.available.clone().unwrap());
        let Request::Download {
            generation: v3_gen, ..
        } = incoming.try_recv().unwrap()
        else {
            panic!("expected Request::Download");
        };
        outgoing
            .send(Reply::Checked {
                found: Ok(None),
                installable: Ok(()),
                manual: false,
            })
            .unwrap();
        outgoing
            .send(Reply::Downloaded {
                generation: v3_gen,
                result: Ok(()),
            })
            .unwrap();
        e.poll_updates(&ctx);
        assert!(e.updates.available.is_none());
        assert!(matches!(e.updates.download, Download::Idle));
    }

    #[test]
    fn checked_during_install_still_restarts_after_handoff_succeeds() {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let (requests, incoming) = mpsc::channel();
        let (outgoing, replies) = mpsc::channel();
        e.updates.requests = Some(requests);
        e.updates.replies = Some(replies);

        let v2 = Release {
            version: "0.12.0".into(),
            url: "https://example.test/v0.12.0".into(),
            published_at: None,
        };
        let v3 = Release {
            version: "0.13.0".into(),
            url: "https://example.test/v0.13.0".into(),
            published_at: None,
        };

        e.updates.available = Some(v2.clone());
        e.download_update(v2);
        let Request::Download {
            generation: v2_gen, ..
        } = incoming.try_recv().unwrap()
        else {
            panic!("expected Request::Download");
        };
        outgoing
            .send(Reply::Downloaded {
                generation: v2_gen,
                result: Ok(()),
            })
            .unwrap();
        e.poll_updates(&ctx);
        assert!(matches!(e.updates.download, Download::Ready));

        e.install_update();
        let Request::Install {
            generation: install_gen,
        } = incoming.try_recv().unwrap()
        else {
            panic!("expected Request::Install");
        };
        assert_eq!(install_gen, v2_gen);

        // An in-flight check discovers v3 just before the worker reports that
        // the v2 handoff succeeded and spawned the updater helper.
        outgoing
            .send(Reply::Checked {
                found: Ok(Some(v3)),
                installable: Ok(()),
                manual: false,
            })
            .unwrap();
        outgoing
            .send(Reply::Installing {
                generation: install_gen,
                result: Ok(()),
            })
            .unwrap();
        e.poll_updates(&ctx);
        assert!(
            e.core.close.take_host_close_request(),
            "a completed handoff must still close the app so the waiting helper can finish"
        );
    }
}
