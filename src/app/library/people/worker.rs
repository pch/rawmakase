//! Grouping faces on a thread of its own: it keeps the [`Grouper`], takes the faces a
//! scan added or replaced and the catalog's faces again after a person named some,
//! and answers with the groups and suggestions, which the Library writes. An answer
//! worked out before a person's change is still written: the catalog never lets it
//! override a name or a rejection.
use rawmakase_faces::grouping::{FaceEntry, Grouper, Grouping};
use rawmakase_faces::{FACES, GroupingParams};
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

/// What the thread is told.
pub(super) enum Ask {
    /// Every face, rejection and group the catalog has: grouped from nothing,
    /// group ids kept where they hold and new ones above `highest`.
    Reset {
        faces: Vec<FaceEntry>,
        rejections: Vec<(i64, i64)>,
        groups: BTreeMap<i64, i64>,
        highest: i64,
    },
    /// Faces a scan found, and those it replaced.
    Scanned {
        added: Vec<FaceEntry>,
        removed: Vec<i64>,
    },
}

/// The thread, and its answers.
pub(super) struct Worker {
    tx: Option<Sender<(u64, Ask)>>,
    rx: Receiver<(u64, Grouping)>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The last ask sent, and the last one answered.
    sent: u64,
    answered: u64,
}

impl Worker {
    pub(super) fn start(wake: crate::catalog_session::Wake) -> Self {
        Self::with(FACES.grouping, wake)
    }

    fn with(params: GroupingParams, wake: crate::catalog_session::Wake) -> Self {
        let (tx, asks) = channel::<(u64, Ask)>();
        let (answers, rx) = channel();
        let thread = std::thread::Builder::new()
            .name("group-faces".into())
            .spawn(move || {
                let mut grouper = Grouper::new(params);
                // Blocks until asked; ends once the Library lets go.
                while let Ok(first) = asks.recv() {
                    let mut all = vec![first];
                    all.extend(asks.try_iter());
                    let last = all.last().map_or(0, |(n, _)| *n);
                    for (_, ask) in all {
                        match ask {
                            Ask::Reset {
                                faces,
                                rejections,
                                groups,
                                highest,
                            } => {
                                grouper = Grouper::resuming(params, groups, highest);
                                grouper.insert(&faces);
                                for (face, person) in rejections {
                                    grouper.reject(face, person);
                                }
                            }
                            Ask::Scanned { added, removed } => {
                                grouper.remove(&removed);
                                grouper.insert(&added);
                            }
                        }
                    }
                    // One answer covers every ask taken together.
                    if answers.send((last, grouper.grouping())).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            rx,
            thread,
            sent: 0,
            answered: 0,
        }
    }

    pub(super) fn ask(&mut self, ask: Ask) {
        if let Some(tx) = &self.tx
            && tx.send((self.sent + 1, ask)).is_ok()
        {
            self.sent += 1;
        }
    }

    /// The newest answer since the last call, once every ask is answered; `None`
    /// while it works, and when the thread is gone.
    pub(super) fn poll(&mut self) -> Option<Grouping> {
        let mut latest = None;
        loop {
            match self.rx.try_recv() {
                Ok((answered, grouping)) => {
                    self.answered = answered;
                    latest = Some(grouping);
                }
                Err(TryRecvError::Empty) => break,
                // Gone (a panic): nothing is pending any more.
                Err(TryRecvError::Disconnected) => {
                    self.answered = self.sent;
                    break;
                }
            }
        }
        latest.filter(|_| self.answered == self.sent)
    }

    /// Whether it is working on something.
    pub(super) fn busy(&self) -> bool {
        self.answered < self.sent
    }

    /// Lets the thread go: it ends once it has answered what it was asked. Its
    /// handle, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.tx = None;
        self.thread.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(id: i64, angle: f32) -> FaceEntry {
        let r = angle.to_radians();
        FaceEntry {
            id,
            embedding: vec![r.cos(), r.sin()],
            pixels: 100.0,
            person: None,
        }
    }

    fn answer(worker: &mut Worker) -> Grouping {
        let start = std::time::Instant::now();
        loop {
            if let Some(g) = worker.poll() {
                return g;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    /// Asks sent together are answered once, with everything they said.
    #[test]
    fn the_answer_covers_every_ask() {
        let mut worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.ask(Ask::Reset {
            faces: vec![face(1, 0.0), face(2, 5.0)],
            rejections: vec![],
            groups: BTreeMap::new(),
            highest: 9,
        });
        worker.ask(Ask::Scanned {
            added: vec![face(3, 10.0)],
            removed: vec![],
        });
        let grouping = answer(&mut worker);
        assert_eq!(
            grouping.groups.values().copied().collect::<Vec<_>>(),
            [10, 10, 10]
        );
        assert!(!worker.busy());
        // Let go, the thread ends.
        let thread = worker.stop().unwrap();
        thread.join().unwrap();
    }
}
