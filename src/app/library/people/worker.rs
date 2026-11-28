//! Grouping faces on a thread of its own: it keeps the [`Grouper`], reads every face
//! of the catalog once on a connection of its own (at the start, and after all face
//! data is deleted), then takes only what changed: the faces a scan added or replaced,
//! and the faces and rejections a person's change touched. It answers with the groups
//! and suggestions, which the Library writes; an answer worked out before a person's
//! change is still written, as the catalog never lets it override a name or a
//! rejection.
use crate::catalog::FaceReader;
use rawmakase_faces::grouping::{FaceEntry, Grouper, Grouping};
use rawmakase_faces::{FACES, GroupingParams};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

/// What the thread is told.
pub(super) enum Ask {
    /// Every face of the models keyed so, rejection and group of the catalog, read
    /// through `reader`: grouped from nothing, group ids kept where they hold.
    Load(FaceReader, String),
    /// Faces as they are now (added, or named, confirmed, unnamed), those gone, and
    /// rejections made and taken back.
    Changed {
        faces: Vec<FaceEntry>,
        gone: Vec<i64>,
        rejected: Vec<(i64, i64)>,
        unrejected: Vec<(i64, i64)>,
    },
}

/// The thread, and its answers.
pub(super) struct Worker {
    tx: Option<Sender<(u64, Ask)>>,
    rx: Receiver<(u64, Result<Grouping, String>)>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Raised at exit: what is still asked is dropped.
    closing: Arc<AtomicBool>,
    /// The last ask sent, and the last one answered.
    sent: u64,
    answered: u64,
}

impl Worker {
    /// Groups with [`FACES`]' thresholds, which the user's own models share.
    pub(super) fn start(wake: crate::catalog_session::Wake) -> Self {
        Self::with(FACES.grouping, wake)
    }

    fn with(params: GroupingParams, wake: crate::catalog_session::Wake) -> Self {
        let (tx, asks) = channel::<(u64, Ask)>();
        let (answers, rx) = channel();
        let closing = Arc::new(AtomicBool::new(false));
        let closed = closing.clone();
        let thread = std::thread::Builder::new()
            .name("group-faces".into())
            .spawn(move || {
                let mut grouper = Grouper::new(params);
                // Blocks until asked; ends once the Library lets go.
                while let Ok(first) = asks.recv() {
                    let mut all = vec![first];
                    all.extend(asks.try_iter());
                    let last = all.last().map_or(0, |(n, _)| *n);
                    // A load makes everything asked before it moot.
                    let from = all
                        .iter()
                        .rposition(|(_, a)| matches!(a, Ask::Load(..)))
                        .unwrap_or(0);
                    let mut failed = None;
                    for (_, ask) in all.into_iter().skip(from) {
                        if closed.load(Ordering::Relaxed) {
                            return;
                        }
                        match ask {
                            Ask::Load(reader, model) => match reader.read(&model) {
                                Ok(read) => {
                                    let groups: BTreeMap<i64, i64> = read
                                        .faces
                                        .iter()
                                        .filter_map(|f| Some((f.id.0, f.cluster?)))
                                        .collect();
                                    grouper = Grouper::resuming(params, groups, read.highest_group);
                                    let faces: Vec<FaceEntry> =
                                        read.faces.iter().map(super::entry).collect();
                                    grouper.insert(&faces);
                                    for (face, person) in read.rejections {
                                        grouper.reject(face.0, person.0);
                                    }
                                }
                                Err(e) => failed = Some(format!("{e:#}")),
                            },
                            Ask::Changed {
                                faces,
                                gone,
                                rejected,
                                unrejected,
                            } => {
                                grouper.remove(&gone);
                                grouper.insert(&faces);
                                for (face, person) in rejected {
                                    grouper.reject(face, person);
                                }
                                for (face, person) in unrejected {
                                    grouper.unreject(face, person);
                                }
                            }
                        }
                    }
                    if closed.load(Ordering::Relaxed) {
                        return;
                    }
                    // One answer covers every ask taken together.
                    let answer = match failed {
                        Some(e) => Err(e),
                        None => Ok(grouper.grouping()),
                    };
                    if answers.send((last, answer)).is_err() {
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
            closing,
            sent: 0,
            answered: 0,
        }
    }

    /// A worker whose thread is gone, as after a panic.
    #[cfg(test)]
    pub(super) fn lost() -> Self {
        let mut worker = Self::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.tx = None;
        if let Some(thread) = &worker.thread {
            while !thread.is_finished() {
                std::thread::yield_now();
            }
        }
        worker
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
    pub(super) fn poll(&mut self) -> Option<Result<Grouping, String>> {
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

    /// Whether its thread is gone: it panicked, or could not be started.
    pub(super) fn gone(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Lets the thread go: it drops what is still asked and ends after the step it is
    /// on. Its handle, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.closing.store(true, Ordering::Relaxed);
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
                return g.unwrap();
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    /// Asks sent together are answered once, with everything they said.
    #[test]
    fn the_answer_covers_every_ask() {
        let mut worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.ask(Ask::Changed {
            faces: vec![face(1, 0.0), face(2, 5.0)],
            gone: vec![],
            rejected: vec![],
            unrejected: vec![],
        });
        worker.ask(Ask::Changed {
            faces: vec![face(3, 10.0)],
            gone: vec![],
            rejected: vec![],
            unrejected: vec![],
        });
        let grouping = answer(&mut worker);
        assert_eq!(grouping.groups.len(), 3);
        assert!(!worker.busy());
        // Let go, the thread ends.
        let thread = worker.stop().unwrap();
        thread.join().unwrap();
    }
}
