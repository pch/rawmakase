//! Autosave policy. Protected edits can be exported, but never become write jobs.
use std::time::{Duration, Instant};

/// How long edits must pause before autosave writes them.
const SETTLE: Duration = Duration::from_millis(600);

/// Names one save begun, so its result is taken only while it is the save in
/// flight: one finishing after the edit was opened again, its changes
/// forgotten or another save begun is refused. Unique in the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveTicket(u64);
impl SaveTicket {
    fn next() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Default)]
pub enum SaveState {
    #[default]
    Clean,
    Pending(Instant),
    /// Being written, by the save `ticket` names; `changed` is when the edit
    /// changed again since, and so still needs saving afterwards.
    Saving {
        ticket: SaveTicket,
        changed: Option<Instant>,
    },
    Failed {
        retry_after: Instant,
        error: String,
    },
    Protected(String),
}
impl SaveState {
    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Protected(_))
    }
    pub fn needs_save(&self) -> bool {
        matches!(
            self,
            Self::Pending(_) | Self::Saving { .. } | Self::Failed { .. }
        )
    }
    pub fn mark_changed(&mut self) {
        match self {
            Self::Protected(_) => {}
            Self::Saving { changed, .. } => *changed = Some(Instant::now()),
            _ => *self = Self::Pending(Instant::now()),
        }
    }
    /// How long until autosave is due, while it waits for edits to pause or for a
    /// failed save's retry; the interface wakes then rather than polling. `None`
    /// once it is due: whatever still holds it back (a drag, a save in flight)
    /// wakes the interface itself when it ends.
    pub fn due_in(&self) -> Option<Duration> {
        let left = match self {
            Self::Pending(at) => SETTLE.checked_sub(at.elapsed()),
            Self::Failed { retry_after, .. } => retry_after.checked_duration_since(Instant::now()),
            _ => None,
        };
        left.filter(|left| !left.is_zero())
    }
    pub fn ready(&self) -> bool {
        match self {
            Self::Pending(at) => at.elapsed() > SETTLE,
            Self::Failed { retry_after, .. } => Instant::now() >= *retry_after,
            _ => false,
        }
    }
    pub fn saved(&mut self) {
        *self = Self::Clean;
    }
    /// Nothing is left to save, unless the edit is protected, which stays so.
    pub fn settled(&mut self) {
        if !self.is_protected() {
            self.saved();
        }
    }
    /// A save begins, with the edit as it is now: it replaces one in flight,
    /// whose result no longer counts.
    pub fn saving(&mut self) -> SaveTicket {
        let ticket = SaveTicket::next();
        *self = Self::Saving {
            ticket,
            changed: None,
        };
        ticket
    }
    /// Save `ticket` finished. Returns false when it no longer applies: the
    /// document was reloaded, its edits forgotten or another save begun
    /// meanwhile.
    pub fn finished(&mut self, ticket: SaveTicket, result: Result<(), String>) -> bool {
        let Self::Saving {
            ticket: current,
            changed,
        } = *self
        else {
            return false;
        };
        if current != ticket {
            return false;
        }
        match (result, changed) {
            (Err(error), _) => self.failed(error),
            (Ok(()), Some(at)) => *self = Self::Pending(at),
            (Ok(()), None) => self.saved(),
        }
        true
    }
    pub fn protect(&mut self, reason: String) {
        *self = Self::Protected(reason);
    }
    pub fn failed(&mut self, error: String) {
        *self = Self::Failed {
            retry_after: Instant::now() + Duration::from_millis(600),
            error,
        };
    }
    /// A save that failed is tried again at once, as after its file was
    /// found again.
    pub fn retry_now(&mut self) {
        if let Self::Failed { retry_after, .. } = self {
            *retry_after = Instant::now();
        }
    }
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Failed { error, .. } | Self::Protected(error) => Some(error),
            _ => None,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn autosave_is_due_once_edits_settle_and_never_when_clean() {
        let mut state = SaveState::default();
        assert_eq!(state.due_in(), None);
        state.mark_changed();
        let due = state.due_in().unwrap();
        assert!(due <= SETTLE && due > SETTLE / 2, "{due:?}");
        let _ = state.saving();
        assert_eq!(state.due_in(), None);
        // Once due, nothing more to wait for, however long a drag holds it back.
        let settled = SaveState::Pending(Instant::now() - SETTLE * 2);
        assert!(settled.ready());
        assert_eq!(settled.due_in(), None);
    }
    #[test]
    fn protected_edits_never_autosave_and_failures_remain_pending() {
        let mut state = SaveState::default();
        state.mark_changed();
        assert!(state.needs_save());
        state.failed("Read-only device".into());
        assert!(state.needs_save());
        assert_eq!(state.message(), Some("Read-only device"));
        state.protect("Conflicting source identity".into());
        state.mark_changed();
        assert!(!state.needs_save());
        assert!(!state.ready());
        assert_eq!(state.message(), Some("Conflicting source identity"));
        state.saved();
        assert!(!state.is_protected());
        assert!(!state.needs_save());
    }
    #[test]
    fn an_edit_during_a_background_save_still_needs_saving() {
        let mut state = SaveState::default();
        state.mark_changed();
        let ticket = state.saving();
        assert!(state.needs_save());
        assert!(!state.ready());
        assert!(state.finished(ticket, Ok(())));
        assert!(!state.needs_save());

        state.mark_changed();
        let ticket = state.saving();
        state.mark_changed();
        assert!(state.finished(ticket, Ok(())));
        assert!(matches!(state, SaveState::Pending(_)));

        let ticket = state.saving();
        assert!(state.finished(ticket, Err("Disk full".into())));
        assert_eq!(state.message(), Some("Disk full"));

        let ticket = state.saving();
        state.saved();
        assert!(!state.finished(ticket, Ok(())));

        // A save begun over one in flight: only the newer one's result counts.
        state.mark_changed();
        let first = state.saving();
        let second = state.saving();
        assert!(!state.finished(first, Ok(())));
        assert!(state.needs_save());
        assert!(state.finished(second, Err("Disk full".into())));
        assert_eq!(state.message(), Some("Disk full"));
    }
}
