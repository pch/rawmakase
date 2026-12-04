//! The window's close guard: Ask before quitting, waiting for pending work or a
//! save in flight, closing anyway or without saving, and the shared quit
//! deadline (`docs/shutdown.md`).
use std::time::Instant;

/// Which confirmation UI the close guard wants the host to display while
/// deferring a close or quit request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum PendingModal {
    /// "Quit RAWmakase?" ("Ask before quitting" preference).
    ConfirmQuit,
    /// "Work still pending" (blocking work, save in flight, or save failed).
    PendingWork,
}

/// Core decision returned to the host in response to a close/quit event,
/// modal answer, or pending-work completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum QuitDecision {
    /// Closing may proceed now (no modal needed; proceed to exit hook).
    Allow,
    /// Refuse the close for now and present (or keep open) the given modal.
    Defer(PendingModal),
    /// Programmatically close the window now (after confirming Quit, choosing
    /// Close anyway / Close without saving, Restart to Update staging, or
    /// pending work finishing while waiting to close).
    ExitNow,
}

/// What a viewport close request asks the editor to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CloseDecision {
    /// Show the "Quit RAWmakase?" confirmation before stopping or saving anything.
    AskQuit,
    /// Stop file operations, check pending work and flush the open edit.
    /// `anyway` is `true` when the user chose "Close anyway", "Cancel it and close"
    /// or "Stop sending and close".
    Evaluate { anyway: bool },
}

/// The result of evaluating pending work and flushing the open edit during a close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CloseOutcome {
    /// Nothing blocks closing and the edit is saved (or skipped on a file-change
    /// close-anyway).
    Ready,
    /// Blocking work is still running; refuse the close and ask again once done.
    WaitingForWork,
    /// Saving did not finish before the deadline; refuse the close and ask again
    /// once the save finishes.
    SaveLate,
    /// Saving failed; refuse the close and keep the window open until the user acts.
    SaveFailed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    /// No close is in progress.
    #[default]
    Idle,
    /// The "Quit RAWmakase?" confirmation modal is open.
    AskingQuit,
    /// The "Work still pending" window is open and closing will be requested again
    /// automatically once blocking work and autosave finish.
    WaitingForWork,
    /// The "Work still pending" window is open after a save failure; closing does
    /// not retry automatically.
    SaveFailed,
    /// The user chose "Close anyway", "Cancel it and close" or "Stop sending and
    /// close"; the next close skips pending-work waits and Ask before quitting.
    CloseAnyway,
    /// The close guard approved closing; the exit hook shares `until` as its
    /// deadline.
    Closing { until: Instant },
}

/// State machine for the window's close guard.
///
/// `quit_answered` stays orthogonal to `phase` so an answered "Ask before
/// quitting" confirmation (or "Restart to Update") survives waiting for pending
/// work, a save retry or closing without saving, and resets only on
/// [`Self::keep_editing`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct CloseGuard {
    /// Preferences > General's "Ask before quitting".
    confirm_quit: bool,
    /// Whether the user already answered Quit (or chose Restart to Update).
    quit_answered: bool,
    /// Whether the editor core requested that the host close the window
    /// (for example Restart to Update or File ▸ Close).
    host_close_requested: bool,
    phase: Phase,
}

impl CloseGuard {
    /// Creates a close guard with Preferences > General's "Ask before quitting"
    /// setting.
    pub(in crate::app) fn new(confirm_quit: bool) -> Self {
        Self {
            confirm_quit,
            quit_answered: false,
            host_close_requested: false,
            phase: Phase::Idle,
        }
    }

    /// Whether Preferences > General's "Ask before quitting" is enabled.
    pub(in crate::app) fn confirm_quit(&self) -> bool {
        self.confirm_quit
    }

    /// Updates Preferences > General's "Ask before quitting" setting.
    pub(in crate::app) fn set_confirm_quit(&mut self, confirm_quit: bool) {
        self.confirm_quit = confirm_quit;
    }

    /// Whether the "Quit RAWmakase?" modal is currently open.
    pub(in crate::app) fn is_asking_to_quit(&self) -> bool {
        matches!(self.phase, Phase::AskingQuit)
    }

    /// Whether the "Work still pending" window is currently open.
    pub(in crate::app) fn is_confirming_work(&self) -> bool {
        matches!(self.phase, Phase::WaitingForWork | Phase::SaveFailed)
    }

    /// Whether the close guard will automatically re-request closing once work
    /// and autosave finish.
    pub(in crate::app) fn is_waiting_for_work(&self) -> bool {
        matches!(self.phase, Phase::WaitingForWork)
    }

    /// Which confirmation modal is currently open, if any.
    pub(in crate::app) fn pending_modal(&self) -> Option<PendingModal> {
        match self.phase {
            Phase::AskingQuit => Some(PendingModal::ConfirmQuit),
            Phase::WaitingForWork | Phase::SaveFailed => Some(PendingModal::PendingWork),
            Phase::Idle | Phase::CloseAnyway | Phase::Closing { .. } => None,
        }
    }

    /// Records a core-initiated request for the host to close the window.
    pub(in crate::app) fn request_host_close(&mut self) {
        self.host_close_requested = true;
    }

    /// Consumes any pending core-initiated request to close the window.
    pub(in crate::app) fn take_host_close_request(&mut self) -> bool {
        std::mem::take(&mut self.host_close_requested)
    }

    /// Whether a close is currently being confirmed, waited on or going ahead.
    pub(in crate::app) fn is_active(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Handles a viewport close request.
    ///
    /// When "Ask before quitting" is enabled and the user has not yet answered
    /// Quit (nor chosen "Close anyway"), enters `AskingQuit` before anything is
    /// stopped or saved. Otherwise consumes any one-shot "Close anyway" override
    /// and asks the editor to evaluate pending work and flush edits.
    pub(in crate::app) fn on_close_requested(&mut self) -> CloseDecision {
        if self.confirm_quit && !self.quit_answered && !matches!(self.phase, Phase::CloseAnyway) {
            self.phase = Phase::AskingQuit;
            return CloseDecision::AskQuit;
        }
        let anyway = matches!(self.phase, Phase::CloseAnyway);
        if anyway {
            self.phase = Phase::Idle;
        }
        CloseDecision::Evaluate { anyway }
    }

    /// Records the result of evaluating pending work and flushing edits.
    ///
    /// Returns `true` when closing may proceed (storing `until` for the exit
    /// hook), or `false` when the close must be refused and the "Work still
    /// pending" window shown.
    pub(in crate::app) fn finish_close_evaluation(
        &mut self,
        outcome: CloseOutcome,
        until: Instant,
    ) -> bool {
        match outcome {
            CloseOutcome::Ready => {
                self.phase = Phase::Closing { until };
                true
            }
            CloseOutcome::WaitingForWork | CloseOutcome::SaveLate => {
                self.phase = Phase::WaitingForWork;
                false
            }
            CloseOutcome::SaveFailed => {
                self.phase = Phase::SaveFailed;
                false
            }
        }
    }

    /// Records the result of evaluating pending work and flushing edits,
    /// returning the host [`QuitDecision`].
    pub(in crate::app) fn evaluate_decision(
        &mut self,
        outcome: CloseOutcome,
        until: Instant,
    ) -> QuitDecision {
        if self.finish_close_evaluation(outcome, until) {
            QuitDecision::Allow
        } else {
            QuitDecision::Defer(PendingModal::PendingWork)
        }
    }

    /// Records the user's answer to "Quit RAWmakase?".
    ///
    /// Returns `true` when the user chose Quit and the editor should re-request
    /// closing the window.
    pub(in crate::app) fn answer_quit(&mut self, quit: bool) -> bool {
        if matches!(self.phase, Phase::AskingQuit) {
            self.phase = Phase::Idle;
        }
        if quit {
            self.quit_answered = true;
        }
        quit
    }

    /// Marks the quit question as already answered for Restart to Update, so
    /// "Ask before quitting" does not prompt again when the update closes the
    /// window.
    pub(in crate::app) fn confirm_for_restart(&mut self) {
        self.quit_answered = true;
    }

    /// Ends the waiting-for-work phase once blocking work and autosave have
    /// finished, preserving `quit_answered` so the re-requested close does not
    /// prompt "Ask before quitting" a second time.
    pub(in crate::app) fn finish_waiting_for_work(&mut self) {
        if matches!(self.phase, Phase::WaitingForWork) {
            self.phase = Phase::Idle;
        }
    }

    /// Cancels the pending close ("Keep editing"): hides the pending-work window,
    /// stops waiting to close after work, and clears `quit_answered` so the next
    /// close asks again when "Ask before quitting" is enabled.
    pub(in crate::app) fn keep_editing(&mut self) {
        self.phase = Phase::Idle;
        self.quit_answered = false;
        self.host_close_requested = false;
    }

    /// Arms the one-shot "Close anyway" override ("Close anyway", "Cancel it and
    /// close" or "Stop sending and close"): hides the pending-work window, stops
    /// waiting for work, and lets the next close skip pending-work waits and
    /// "Ask before quitting".
    pub(in crate::app) fn request_close_anyway(&mut self) {
        self.phase = Phase::CloseAnyway;
    }

    /// Clears the pending-work window and any automatic close-after-work wait
    /// after the user chose "Close without saving", keeping `quit_answered` so
    /// the re-requested close proceeds without prompting again.
    pub(in crate::app) fn close_without_saving(&mut self) {
        self.phase = Phase::Idle;
    }

    /// Takes the quit deadline recorded when the close guard approved closing.
    ///
    /// Returns `None` when exiting without going through the close guard (for
    /// example macOS Dock quit or logout with nothing pending), so the exit hook
    /// starts a fresh deadline.
    pub(in crate::app) fn take_deadline(&mut self) -> Option<Instant> {
        match self.phase {
            Phase::Closing { until } => {
                self.phase = Phase::Idle;
                Some(until)
            }
            _ => None,
        }
    }

    /// Whether a one-shot "Close anyway" override is armed for the next close.
    #[cfg(test)]
    pub(in crate::app) fn is_close_anyway(&self) -> bool {
        matches!(self.phase, Phase::CloseAnyway)
    }

    /// The quit deadline recorded when closing was approved, if any.
    #[cfg(test)]
    pub(in crate::app) fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Closing { until } => Some(until),
            _ => None,
        }
    }

    /// Whether the user has already answered Quit (or chosen Restart to Update).
    #[cfg(test)]
    pub(in crate::app) fn quit_answered(&self) -> bool {
        self.quit_answered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        CloseRequest {
            expected: CloseDecision,
        },
        Eval {
            outcome: CloseOutcome,
            proceeds: bool,
        },
        AnswerQuit {
            quit: bool,
            reclose: bool,
        },
        PollWorkDone {
            done: bool,
            reclose: bool,
        },
        KeepEditing,
        CloseAnyway,
        CloseWithoutSaving,
        ConfirmForRestart,
        SetConfirmQuit(bool),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Snapshot {
        confirm_quit: bool,
        quit_answered: bool,
        asking_to_quit: bool,
        confirming_work: bool,
        waiting_for_work: bool,
        close_anyway: bool,
        active: bool,
        has_deadline: bool,
    }

    fn snap(guard: &CloseGuard) -> Snapshot {
        Snapshot {
            confirm_quit: guard.confirm_quit(),
            quit_answered: guard.quit_answered(),
            asking_to_quit: guard.is_asking_to_quit(),
            confirming_work: guard.is_confirming_work(),
            waiting_for_work: guard.is_waiting_for_work(),
            close_anyway: guard.is_close_anyway(),
            active: guard.is_active(),
            has_deadline: guard.deadline().is_some(),
        }
    }

    fn run_case(name: &str, confirm_quit: bool, steps: &[Step], expected: Snapshot) {
        let mut guard = CloseGuard::new(confirm_quit);
        let until = Instant::now();
        for (i, &step) in steps.iter().enumerate() {
            match step {
                Step::CloseRequest { expected } => {
                    assert_eq!(
                        guard.on_close_requested(),
                        expected,
                        "{name} step {i}: on_close_requested"
                    );
                }
                Step::Eval { outcome, proceeds } => {
                    assert_eq!(
                        guard.finish_close_evaluation(outcome, until),
                        proceeds,
                        "{name} step {i}: finish_close_evaluation"
                    );
                }
                Step::AnswerQuit { quit, reclose } => {
                    assert_eq!(
                        guard.answer_quit(quit),
                        reclose,
                        "{name} step {i}: answer_quit"
                    );
                }
                Step::PollWorkDone { done, reclose } => {
                    let triggered = if guard.is_waiting_for_work() && done {
                        guard.finish_waiting_for_work();
                        true
                    } else {
                        false
                    };
                    assert_eq!(
                        triggered, reclose,
                        "{name} step {i}: finish_waiting_for_work"
                    );
                }
                Step::KeepEditing => guard.keep_editing(),
                Step::CloseAnyway => guard.request_close_anyway(),
                Step::CloseWithoutSaving => guard.close_without_saving(),
                Step::ConfirmForRestart => guard.confirm_for_restart(),
                Step::SetConfirmQuit(v) => guard.set_confirm_quit(v),
            }
        }
        assert_eq!(snap(&guard), expected, "{name}: final state");
    }

    #[test]
    fn table_driven_close_guard_transitions() {
        let cases: &[(&str, bool, &[Step], Snapshot)] = &[
            (
                "default close ready proceeds with deadline",
                false,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: false,
                    quit_answered: false,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
            (
                "work running waits and auto-closes once finished",
                false,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::WaitingForWork,
                        proceeds: false,
                    },
                    Step::PollWorkDone {
                        done: false,
                        reclose: false,
                    },
                    Step::PollWorkDone {
                        done: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: false,
                    quit_answered: false,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
            (
                "stalled autosave waits and closes without saving clearing wait",
                false,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::SaveLate,
                        proceeds: false,
                    },
                    Step::CloseWithoutSaving,
                    // poll_work_done must not fire after Close without saving.
                    Step::PollWorkDone {
                        done: true,
                        reclose: false,
                    },
                ],
                Snapshot {
                    confirm_quit: false,
                    quit_answered: false,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: false,
                    has_deadline: false,
                },
            ),
            (
                "save failed never auto-closes when idle",
                false,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::SaveFailed,
                        proceeds: false,
                    },
                    Step::PollWorkDone {
                        done: true,
                        reclose: false,
                    },
                ],
                Snapshot {
                    confirm_quit: false,
                    quit_answered: false,
                    asking_to_quit: false,
                    confirming_work: true,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: false,
                },
            ),
            (
                "ask before quitting cancel resets to idle and asks again",
                true,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                    Step::AnswerQuit {
                        quit: false,
                        reclose: false,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: false,
                    asking_to_quit: true,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: false,
                },
            ),
            (
                "ask before quitting answered survives waiting for work and auto-close",
                true,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                    Step::AnswerQuit {
                        quit: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::WaitingForWork,
                        proceeds: false,
                    },
                    Step::PollWorkDone {
                        done: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: true,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
            (
                "ask before quitting answered survives close without saving",
                true,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                    Step::AnswerQuit {
                        quit: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::SaveFailed,
                        proceeds: false,
                    },
                    Step::CloseWithoutSaving,
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: true,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
            (
                "keep editing clears quit_answered so next close asks again",
                true,
                &[
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                    Step::AnswerQuit {
                        quit: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::WaitingForWork,
                        proceeds: false,
                    },
                    Step::KeepEditing,
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: false,
                    asking_to_quit: true,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: false,
                },
            ),
            (
                "close anyway bypasses ask-before-quitting once and is consumed",
                true,
                &[
                    Step::CloseAnyway,
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: true },
                    },
                    // If that close still failed to save, the next close is no longer close-anyway.
                    Step::Eval {
                        outcome: CloseOutcome::SaveFailed,
                        proceeds: false,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::AskQuit,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: false,
                    asking_to_quit: true,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: false,
                },
            ),
            (
                "restart to update skips ask-before-quitting and survives waiting for work",
                true,
                &[
                    Step::ConfirmForRestart,
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::WaitingForWork,
                        proceeds: false,
                    },
                    Step::PollWorkDone {
                        done: true,
                        reclose: true,
                    },
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: true,
                    quit_answered: true,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
            (
                "toggling confirm_quit off lets close proceed immediately",
                true,
                &[
                    Step::SetConfirmQuit(false),
                    Step::CloseRequest {
                        expected: CloseDecision::Evaluate { anyway: false },
                    },
                    Step::Eval {
                        outcome: CloseOutcome::Ready,
                        proceeds: true,
                    },
                ],
                Snapshot {
                    confirm_quit: false,
                    quit_answered: false,
                    asking_to_quit: false,
                    confirming_work: false,
                    waiting_for_work: false,
                    close_anyway: false,
                    active: true,
                    has_deadline: true,
                },
            ),
        ];

        for &(name, confirm_quit, steps, expected) in cases {
            run_case(name, confirm_quit, steps, expected);
        }
    }

    #[test]
    fn take_deadline_returns_recorded_deadline_once_and_none_without_close_guard() {
        let mut guard = CloseGuard::new(false);
        // Direct exit (e.g. macOS Dock quit / logout with nothing pending).
        assert!(guard.take_deadline().is_none());

        let until = Instant::now();
        assert_eq!(
            guard.on_close_requested(),
            CloseDecision::Evaluate { anyway: false }
        );
        assert!(guard.finish_close_evaluation(CloseOutcome::Ready, until));
        assert_eq!(guard.take_deadline(), Some(until));
        assert!(guard.take_deadline().is_none());
        assert!(!guard.is_active());
    }

    #[test]
    fn finish_waiting_for_work_is_noop_outside_waiting_for_work() {
        let mut guard = CloseGuard::new(false);
        guard.finish_waiting_for_work();
        assert!(!guard.is_active());

        let until = Instant::now();
        assert!(!guard.finish_close_evaluation(CloseOutcome::SaveFailed, until));
        guard.finish_waiting_for_work();
        assert!(guard.is_confirming_work());
        assert!(!guard.is_waiting_for_work());

        guard.request_close_anyway();
        guard.finish_waiting_for_work();
        assert!(guard.is_close_anyway());
    }
}
