//! Grouping faces on a thread of its own: it keeps the [`Grouper`], reads every face
//! of the catalog once on a connection of its own (at the start, and again after a
//! change that may take faces away or change whose they are), then takes only what
//! changed: the faces a scan added or replaced, and the faces and rejections a
//! person's change touched. It answers with the groups
//! and suggestions, which the Library writes; an answer worked out before a person's
//! change is still written, as the catalog never lets it override a name or a
//! rejection.
//!
//! A load asked, or the Library letting go, stops what the thread works on part
//! way, a load as well as a change and the grouping after it: what it worked on is
//! moot, and a grouper cut short is dropped, as it holds only part of the faces.
use crate::catalog::FaceReader;
use rawmakase_cancel::Cancel;
use rawmakase_faces::grouping::{FaceEntry, Grouper, Grouping};
use rawmakase_faces::{FACES, GroupingParams};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

/// What the thread is told.
pub(crate) enum Ask {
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
pub(crate) struct Answer {
    pub(crate) grouping: Grouping,
    pub(crate) known: BTreeSet<i64>,
}

/// The thread, and its answers.
pub(crate) struct Worker {
    tx: Option<Sender<(u64, Ask)>>,
    rx: Receiver<(u64, Result<Answer, String>)>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Raised at exit, or when the Library lets go: what is still asked is dropped, and
    /// a load of every face stops part way.
    closing: Arc<AtomicBool>,
    /// Raised by a load asked, and at exit: the thread stops what it works on part
    /// way, and lowers it when it takes up the newest load.
    halt: Arc<AtomicBool>,
    /// The number of the last load asked.
    newest_load: Arc<AtomicU64>,
    /// The last ask sent, and the last one answered.
    sent: u64,
    answered: u64,
    /// Answers [`Worker::wait`] took, which [`Worker::poll`] reads first.
    #[cfg(any(test, feature = "test-support"))]
    early: Vec<(u64, Result<Answer, String>)>,
    /// How many times it was asked to read every face, for the tests.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) loads: usize,
}

impl Worker {
    /// Groups with [`FACES`]' thresholds.
    pub(crate) fn start(wake: crate::catalog_session::Wake) -> Self {
        Self::with(FACES.grouping, wake)
    }

    fn with(params: GroupingParams, wake: crate::catalog_session::Wake) -> Self {
        let (tx, asks) = channel::<(u64, Ask)>();
        let (answers, rx) = channel();
        let closing = Arc::new(AtomicBool::new(false));
        let halt = Arc::new(AtomicBool::new(false));
        let newest_load = Arc::new(AtomicU64::new(0));
        let (closed, halted, newest) = (closing.clone(), halt.clone(), newest_load.clone());
        let thread = std::thread::Builder::new()
            .name("group-faces".into())
            .spawn(move || {
                // `None` until every face was read: a change is then answered with an
                // error. Work cut short drops it, as it holds only part of the faces.
                let mut grouper: Option<Grouper> = None;
                let mut known: BTreeSet<i64> = BTreeSet::new();
                let stop = || closed.load(Ordering::Relaxed);
                // Blocks until asked; ends once the Library lets go.
                'asks: while let Ok(first) = asks.recv() {
                    let mut all = vec![first];
                    all.extend(asks.try_iter());
                    let last = all.last().map_or(0, |(n, _)| *n);
                    // A load makes everything asked before it moot.
                    let from = all
                        .iter()
                        .rposition(|(_, a)| matches!(a, Ask::Load(..)))
                        .unwrap_or(0);
                    let mut failed = None;
                    for (n, ask) in all.into_iter().skip(from) {
                        if stop() {
                            return;
                        }
                        // Raised by a newer load, or at exit: what this works on is moot.
                        let cancel = Cancel::new(&halted);
                        match ask {
                            Ask::Load(reader, model) => {
                                // Lowered only for the newest load: one asked after it
                                // raised the flag before it was sent. Closing raises it
                                // after it says so, so a close this lowering hid is
                                // seen here.
                                halted.store(false, Ordering::SeqCst);
                                if closed.load(Ordering::SeqCst) {
                                    return;
                                }
                                if newest.load(Ordering::SeqCst) > n {
                                    continue 'asks;
                                }
                                match reader.read(&model) {
                                    Ok(read) => {
                                        let groups: BTreeMap<i64, i64> = read
                                            .faces
                                            .iter()
                                            .filter_map(|f| Some((f.id.0, f.cluster?)))
                                            .collect();
                                        let faces: Vec<FaceEntry> =
                                            read.faces.iter().map(super::entry).collect();
                                        // The long step: it stops part way once the
                                        // Library lets go, or a newer load is asked.
                                        let Some(mut built) =
                                            Grouper::load(params, groups, &faces, cancel)
                                        else {
                                            grouper = None;
                                            continue 'asks;
                                        };
                                        for (face, person) in read.rejections {
                                            built.reject(face.0, person.0);
                                        }
                                        grouper = Some(built);
                                        known = faces.iter().map(|f| f.id).collect();
                                        failed = None;
                                    }
                                    Err(e) => {
                                        grouper = None;
                                        failed = Some(format!("{e:#}"));
                                    }
                                }
                            }
                            Ask::Changed {
                                faces,
                                gone,
                                rejected,
                                unrejected,
                            } => {
                                let Some(held) = grouper.take() else {
                                    failed.get_or_insert_with(|| {
                                        "the faces could not be read".to_string()
                                    });
                                    continue;
                                };
                                let Some(mut updated) = held.update(&gone, &faces, cancel) else {
                                    continue 'asks;
                                };
                                for id in &gone {
                                    known.remove(id);
                                }
                                known.extend(faces.iter().map(|f| f.id));
                                for (face, person) in rejected {
                                    updated.reject(face, person);
                                }
                                for (face, person) in unrejected {
                                    updated.unreject(face, person);
                                }
                                grouper = Some(updated);
                            }
                        }
                    }
                    if stop() {
                        return;
                    }
                    // One answer covers every ask taken together. Work cut short by a
                    // newer load answers nothing: that load's answer covers it.
                    let answer = match (failed, grouper.take()) {
                        (Some(e), held) => {
                            grouper = held;
                            Err(e)
                        }
                        (None, Some(held)) => match held.grouping_until(Cancel::new(&halted)) {
                            Some((held, grouping)) => {
                                grouper = Some(held);
                                Ok(Answer {
                                    grouping,
                                    known: known.clone(),
                                })
                            }
                            None => continue,
                        },
                        (None, None) => Err("the faces could not be read".to_string()),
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
            halt,
            newest_load,
            sent: 0,
            answered: 0,
            #[cfg(any(test, feature = "test-support"))]
            early: Vec::new(),
            #[cfg(any(test, feature = "test-support"))]
            loads: 0,
        }
    }

    /// Waits until everything asked is answered, without reading the answer.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn wait(&mut self) {
        while self.early.last().is_none_or(|(n, _)| *n < self.sent) {
            let answer = self
                .rx
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("grouping never answered");
            self.early.push(answer);
        }
    }

    /// A worker whose thread is gone, as after a panic.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn lost() -> Self {
        let mut worker = Self::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.tx = None;
        if let Some(thread) = &worker.thread {
            while !thread.is_finished() {
                std::thread::yield_now();
            }
        }
        worker
    }

    pub(crate) fn ask(&mut self, ask: Ask) {
        if matches!(ask, Ask::Load(..)) {
            #[cfg(any(test, feature = "test-support"))]
            {
                self.loads += 1;
            }
            // Before it is sent, so the thread can't take it up first and then be
            // stopped by its own load.
            self.newest_load.store(self.sent + 1, Ordering::SeqCst);
            self.halt.store(true, Ordering::SeqCst);
        }
        if let Some(tx) = &self.tx
            && tx.send((self.sent + 1, ask)).is_ok()
        {
            self.sent += 1;
        }
    }

    /// The newest answer since the last call, once it answers the last ask; `None`
    /// while it works, and when the thread is gone.
    pub(crate) fn poll(&mut self) -> Option<Result<Answer, String>> {
        let mut latest = None;
        #[cfg(any(test, feature = "test-support"))]
        for (answered, grouping) in std::mem::take(&mut self.early) {
            self.answered = answered;
            latest = Some((answered, grouping));
        }
        loop {
            match self.rx.try_recv() {
                Ok((answered, grouping)) => {
                    self.answered = answered;
                    latest = Some((answered, grouping));
                }
                Err(TryRecvError::Empty) => break,
                // Gone (a panic): nothing is pending any more, but an answer it sent
                // before still answers only the asks up to its own.
                Err(TryRecvError::Disconnected) => {
                    self.answered = self.sent;
                    break;
                }
            }
        }
        latest
            .filter(|(answered, _)| *answered == self.sent)
            .map(|(_, grouping)| grouping)
    }

    /// Whether it is working on something.
    pub(crate) fn busy(&self) -> bool {
        self.answered < self.sent
    }

    /// Whether its thread is gone: it panicked, or could not be started.
    pub(crate) fn gone(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Lets the thread go: it drops what is still asked and ends after the step it is
    /// on, or part way through a load. Its handle, to wait for at exit.
    pub(crate) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.closing.store(true, Ordering::SeqCst);
        self.halt.store(true, Ordering::SeqCst);
        self.tx = None;
        self.thread.take()
    }
}

/// Let go of without [`Worker::stop`] (its Library dropped), the thread drops what is
/// still asked as well, and ends after the step it is on, or part way through a load.
impl Drop for Worker {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        self.halt.store(true, Ordering::SeqCst);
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

    /// An answer sent before the thread went is not taken as the answer to an ask it
    /// never took up: what it groups is older than that ask.
    #[test]
    fn an_answer_older_than_the_last_ask_is_dropped_when_the_thread_goes() {
        let mut worker = Worker::lost();
        let (answers, rx) = channel();
        worker.rx = rx;
        worker.sent = 2;
        answers
            .send((
                1,
                Ok(Answer {
                    grouping: Grouping::default(),
                    known: BTreeSet::new(),
                }),
            ))
            .unwrap();
        drop(answers);
        assert!(worker.poll().is_none());
        assert!(!worker.busy());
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

    /// A load asked while another is read or grouped makes it moot: whether the first
    /// is cut short or done first, the one answer given is the newest load's, with the
    /// changes asked after it, never a grouping the first load's faces are in.
    #[test]
    fn a_newer_load_is_the_one_answered() {
        let dir = tempfile::tempdir().unwrap();
        let reader = || {
            crate::catalog::Catalog::open(dir.path().join("c.rawmakase"))
                .unwrap()
                .face_reader()
        };
        drop(crate::catalog::Catalog::create(&dir.path().join("c.rawmakase")).unwrap());
        let mut worker = Worker::with(FACES.grouping, std::sync::Arc::new(|| {}));
        worker.ask(Ask::Load(reader(), FACES.key()));
        worker.ask(Ask::Changed {
            faces: (1..40).map(|i| face(i, i as f32)).collect(),
            gone: vec![],
            rejected: vec![],
            unrejected: vec![],
        });
        worker.ask(Ask::Load(reader(), FACES.key()));
        worker.ask(Ask::Changed {
            faces: vec![face(100, 0.0)],
            gone: vec![],
            rejected: vec![],
            unrejected: vec![],
        });
        let start = std::time::Instant::now();
        let answer = loop {
            if let Some(a) = worker.poll() {
                break a.unwrap();
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::yield_now();
        };
        assert_eq!(answer.known, BTreeSet::from([100]));
        assert!(!worker.busy());
        worker.stop().unwrap().join().unwrap();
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
