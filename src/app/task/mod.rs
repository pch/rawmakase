//! Generation and cancellation belong to the operation that owns them; [`spawn`]
//! runs one-off background work so that a panic still reaches the UI.
use crate::app::shell::host::Wake;
use crate::app::worker::{Event, latest::panic_message};
use std::{
    panic::{self, AssertUnwindSafe},
    sync::mpsc::Sender,
};

pub(in crate::app) mod lifecycle;
pub(in crate::app) use lifecycle::{Stopping, Task, Waited, wait_for};

/// Runs `work` on a thread of its own; it reports through the events it sends.
/// Should it panic, `failed` sends whatever the UI needs to stop waiting for it,
/// given the panic's message. Either way `wake` notifies the host afterwards to read them.
pub(in crate::app) fn spawn(
    events: Sender<Event>,
    wake: Wake,
    work: impl FnOnce(&Sender<Event>) + Send + 'static,
    failed: impl FnOnce(&Sender<Event>, String) + Send + 'static,
) {
    spawn_joinable(events, wake, work, failed);
}

/// [`spawn`], keeping the thread's handle for a worker the exit sequence
/// waits for (`Stopping`).
pub(in crate::app) fn spawn_joinable(
    events: Sender<Event>,
    wake: Wake,
    work: impl FnOnce(&Sender<Event>) + Send + 'static,
    failed: impl FnOnce(&Sender<Event>, String) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Err(panic) = panic::catch_unwind(AssertUnwindSafe(|| work(&events))) {
            let message = format!("Stopped unexpectedly: {}", panic_message(&*panic));
            failed(&events, message);
        }
        wake();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell::host::noop_wake;
    use std::time::Duration;

    #[test]
    fn spawned_work_reports_its_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        spawn(
            tx,
            noop_wake(),
            |_| panic!("scan failed"),
            |events, message| {
                let _ = events.send(Event::CatalogWorking(message));
            },
        );
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::CatalogWorking(message)) => {
                assert_eq!(message, "Stopped unexpectedly: scan failed");
            }
            _ => panic!("no failure reported"),
        }
    }

    #[test]
    fn spawned_work_that_finishes_reports_nothing_more() {
        let (tx, rx) = std::sync::mpsc::channel();
        spawn(
            tx,
            noop_wake(),
            |events| {
                let _ = events.send(Event::DialogClosed);
            },
            |_, message| panic!("{message}"),
        );
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(10)),
            Ok(Event::DialogClosed)
        ));
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_err());
    }
}
