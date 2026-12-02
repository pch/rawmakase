//! Grouping faces on a thread of its own: it keeps the [`Grouper`], reads every face
//! of the catalog once on a connection of its own (at the start, and again after a
//! change that may take faces away or change whose they are), then takes only what
//! changed: the faces a scan added or replaced, and the faces and rejections a
//! person's change touched. It answers with the groups
//! and suggestions, which the Library writes; an answer worked out before a person's
//! change is still written, as the catalog never lets it override a name or a
//! rejection.
use crate::catalog::FaceReader;
use rawmakase_cancel::Cancel;
use rawmakase_faces::grouping::{FaceEntry, Grouper, Grouping};
use rawmakase_faces::{FACES, GroupingParams};
use std::collections::{BTreeMap, BTreeSet};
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

/// Grouping's answer, and the faces it knows: only theirs may be written, as a face
/// it doesn't know isn't out of its group, only unread.
pub(super) struct Answer {
    pub(super) grouping: Grouping,
    pub(super) known: BTreeSet<i64>,
}

/// The thread, and its answers.
pub(super) struct Worker {
    tx: Option<Sender<(u64, Ask)>>,
    rx: Receiver<(u64, Result<Answer, String>)>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Raised at exit, or when the Library lets go: what is still asked is dropped, and
    /// a load of every face stops part way.
    closing: Arc<AtomicBool>,
    /// The last ask sent, and the last one answered.
    sent: u64,
    answered: u64,
    /// Answers [`Worker::wait`] took, which [`Worker::poll`] reads first.
    #[cfg(test)]
    early: Vec<(u64, Result<Answer, String>)>,
    /// How many times it was asked to read every face, for the tests.
    #[cfg(test)]
    pub(super) loads: usize,
}

impl Worker {
    /// Groups with [`FACES`]' thresholds.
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
                // Whether every face was read, and which faces grouping holds: until a
                // load succeeds, a change is answered with an error.
                let mut loaded = false;
                let mut known: BTreeSet<i64> = BTreeSet::new();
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
                                    let faces: Vec<FaceEntry> =
                                        read.faces.iter().map(super::entry).collect();
                                    // The long step: it stops part way once the
                                    // Library lets go.
                                    let Some(built) =
                                        Grouper::load(params, groups, &faces, Cancel::new(&closed))
                                    else {
                                        return;
                                    };
                                    grouper = built;
                                    for (face, person) in read.rejections {
                                        grouper.reject(face.0, person.0);
                                    }
                                    known = faces.iter().map(|f| f.id).collect();
                                    loaded = true;
                                    failed = None;
                                }
                                Err(e) => {
                                    loaded = false;
                                    failed = Some(format!("{e:#}"));
                                }
                            },
                            Ask::Changed { .. } if !loaded => {
                                failed.get_or_insert_with(|| {
                                    "the faces could not be read".to_string()
                                });
                            }
                            Ask::Changed {
                                faces,
                                gone,
                                rejected,
                                unrejected,
                            } => {
                                grouper.remove(&gone);
                                grouper.insert(&faces);
                                for id in &gone {
                                    known.remove(id);
                                }
                                known.extend(faces.iter().map(|f| f.id));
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
                        None => Ok(Answer {
                            grouping: grouper.grouping(),
                            known: known.clone(),
                        }),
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
            #[cfg(test)]
            early: Vec::new(),
            #[cfg(test)]
            loads: 0,
        }
    }

    /// Waits until everything asked is answered, without reading the answer.
    #[cfg(test)]
    pub(super) fn wait(&mut self) {
        while self.early.last().is_none_or(|(n, _)| *n < self.sent) {
            let answer = self
                .rx
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("grouping never answered");
            self.early.push(answer);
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
        #[cfg(test)]
        if matches!(ask, Ask::Load(..)) {
            self.loads += 1;
        }
        if let Some(tx) = &self.tx
            && tx.send((self.sent + 1, ask)).is_ok()
        {
            self.sent += 1;
        }
    }

    /// The newest answer since the last call, once every ask is answered; `None`
    /// while it works, and when the thread is gone.
    pub(super) fn poll(&mut self) -> Option<Result<Answer, String>> {
        let mut latest = None;
        #[cfg(test)]
        for (answered, grouping) in std::mem::take(&mut self.early) {
            self.answered = answered;
            latest = Some(grouping);
        }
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
    /// on, or part way through a load. Its handle, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.closing.store(true, Ordering::Relaxed);
        self.tx = None;
        self.thread.take()
    }
}

/// Let go of without [`Worker::stop`] (its Library dropped), the thread drops what is
/// still asked as well, and ends after the step it is on, or part way through a load.
impl Drop for Worker {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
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
                return g.unwrap().grouping;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    /// Asks sent together are answered once, with everything they said.
    #[test]
    fn the_answer_covers_every_ask() {
        let dir = tempfile::tempdir().unwrap();
        let reader = crate::catalog::Catalog::create(&dir.path().join("c.rawmakase"))
            .unwrap()
            .face_reader();
        let mut worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.ask(Ask::Load(reader, FACES.key()));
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

    /// Until a load succeeds grouping knows only part of the faces, so a change asked
    /// for meanwhile is answered with an error, never with a grouping of the faces
    /// the change alone named, which written would take every other face out of its
    /// group.
    #[test]
    fn a_change_before_the_faces_are_read_is_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone.rawmakase");
        let reader = crate::catalog::Catalog::create(&path)
            .unwrap()
            .face_reader();
        std::fs::remove_file(&path).unwrap();
        let mut worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.ask(Ask::Load(reader, FACES.key()));
        let start = std::time::Instant::now();
        let first = loop {
            if let Some(a) = worker.poll() {
                break a;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        };
        assert!(first.is_err(), "the catalog is gone");
        worker.ask(Ask::Changed {
            faces: vec![face(1, 0.0)],
            gone: vec![],
            rejected: vec![],
            unrejected: vec![],
        });
        let start = std::time::Instant::now();
        let second = loop {
            if let Some(a) = worker.poll() {
                break a;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        };
        assert!(second.is_err(), "nothing read to change");
    }

    /// A worker let go of without being stopped (its Library dropped when another
    /// catalog opens) drops what is still asked too, rather than work through it.
    #[test]
    fn a_worker_dropped_drops_what_is_still_asked() {
        let worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        let closing = worker.closing.clone();
        drop(worker);
        assert!(closing.load(Ordering::Relaxed));
    }
}
