//! When the card Import Photos reads stops answering: which photo it is
//! stuck on, and whether it looks faulty.
//!
//! A worn card doesn't fail its reads, it answers them late: the one this was
//! measured on gave the same bytes every time, after up to 100 seconds, and
//! always at the same few photos, in two different readers. The system holds
//! every other read of the card meanwhile, so nothing here can go around it.
//! What the user can do is know which photo it is, and not trust the card
//! again.
//!
//! Times are taken where the photos are read and copied, never where they are
//! shown: a window the system draws late must not make a card look faulty. A
//! run's copies are timed by the chunk read: no reader is so slow that one
//! takes seconds, and what else a photo waits for (the catalog, the drive
//! copied to) isn't the card's doing.
use super::FileReader;
use crate::photo::LensProfiles;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

/// How long a source may take over one read before it isn't answering: of a
/// photo's header for the scan, of a chunk for a copy. The stalls measured
/// on a worn card lasted from 8 seconds to over 100; either read otherwise
/// takes a few milliseconds.
pub(super) const NO_ANSWER: Duration = Duration::from_secs(4);

/// How long after its last answer a source is taken to be awake still, when a
/// run begins. Drives and readers go to sleep after minutes.
const AWAKE: Duration = Duration::from_secs(60);

/// What to do about a card that stalled.
const ADVICE: &str = "The card may be faulty, or not sit well in its reader. Copy your photos \
    off it and check them before you use or format it again.";

/// What the workers noted, also after a panic elsewhere held it: plain data.
pub(super) fn lock<T>(noted: &Mutex<T>) -> MutexGuard<'_, T> {
    noted.lock().unwrap_or_else(PoisonError::into_inner)
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// One time the source didn't answer.
struct Stall {
    /// The photo whose read had waited longest: the one it was stuck on, or
    /// one next to it, as several are read at once.
    photo: PathBuf,
    from: Instant,
    until: Instant,
}

/// The reads of a scan's photos, or of a run's copies.
#[derive(Default)]
pub(super) struct Reads {
    /// Those under way, in the order they began.
    under_way: Vec<(PathBuf, Instant)>,
    /// When the first read ended. Those begun by then may have waited for a
    /// drive to wake, which says nothing of a card.
    warm: Option<Instant>,
    /// When the last read ended.
    answered: Option<Instant>,
    /// The source is on a network, whose stalls have other causes.
    remote: bool,
    stalls: Vec<Stall>,
}

/// `reader`, noting in `reads` how long each photo takes. The lens profiles
/// it reads with are loaded before the clock starts: thousands of them take
/// seconds.
///
/// A read isn't judged when a file was read whole meanwhile, for it or by
/// another thread: that file's size and the reader's speed decide how long
/// both take. The thumbnails read beside the scan take rendered files (JPEG,
/// HEIC, TIFF…) whole, so no read of a source that `listed` one is judged, nor
/// one begun while thumbnails of an earlier source are still read (`stopped`).
/// The copies of such a source still are, as they are timed chunk by chunk.
pub(super) fn timed(
    reader: FileReader,
    lenses: LensProfiles,
    listed: Arc<OnceLock<Vec<PathBuf>>>,
    stopped: Stopped,
    reads: &Arc<Mutex<Reads>>,
) -> FileReader {
    let reads = reads.clone();
    let (remote, rendered) = (OnceLock::new(), OnceLock::new());
    Arc::new(move |path| {
        lenses.current();
        // Asked here as it can wait on a stalled mount.
        let remote = *remote
            .get_or_init(|| rawmakase_fs::volume_facts(path).is_ok_and(|facts| !facts.local));
        // Listed before the first photo is read. By their names alone: opening
        // them all here would keep the first photo waiting.
        let rendered = *rendered.get_or_init(|| {
            let mut listed = listed.get().into_iter().flatten();
            listed.any(|path| !crate::storage::is_raw(path))
        });
        {
            let mut reads = lock(&reads);
            reads.remote = remote;
            reads.began(path, Instant::now());
        }
        let alone = !rendered && !stopped.still_read();
        let before = crate::raw::whole_file_reads_anywhere();
        let fields = reader(path);
        let after = crate::raw::whole_file_reads_anywhere();
        let judged = alone && !read_whole_meanwhile(before, after);
        lock(&reads).ended(path, Instant::now(), judged);
        fields
    })
}

/// Whether a file was being read whole at some time between two answers of
/// [`whole_file_reads_anywhere`](crate::raw::whole_file_reads_anywhere).
fn read_whole_meanwhile(before: (u64, u64), after: (u64, u64)) -> bool {
    let (begun, ended) = before;
    begun != ended || after.0 != begun
}

/// The thumbnail workers told to stop that still read: each finishes the photo
/// it was at, which can be read whole and hold up other reads of the card. Kept
/// for as long as the app runs, as they outlive the dialog. Nothing waits for
/// them: on a card that stalls, that could take minutes.
#[derive(Clone, Default)]
pub(in crate::app::file_ops) struct Stopped(Arc<Mutex<Vec<Weak<AtomicBool>>>>);

impl Stopped {
    /// Stops the workers that hold `flag`, and leaves a new one there for the
    /// next.
    pub(super) fn stop(&self, flag: &mut Arc<AtomicBool>) {
        let old = std::mem::take(flag);
        old.store(true, Ordering::Relaxed);
        let mut stopped = lock(&self.0);
        stopped.retain(|flag| flag.strong_count() > 0);
        stopped.push(Arc::downgrade(&old));
    }

    fn still_read(&self) -> bool {
        lock(&self.0).iter().any(|flag| flag.strong_count() > 0)
    }
}

/// Notes a run's reads in `reads`, from what it tells
/// ([`ImportStep::Reading`](crate::catalog::file_ops::ImportStep::Reading)).
pub(super) struct Copying {
    reads: Arc<Mutex<Reads>>,
    stopped: Stopped,
    /// The photo read now, and whether no thumbnail still was when that began.
    file: Option<(PathBuf, bool)>,
}

impl Copying {
    pub(super) fn new(reads: Arc<Mutex<Reads>>, stopped: Stopped) -> Self {
        Self {
            reads,
            stopped,
            file: None,
        }
    }

    pub(super) fn reading(&mut self, file: Option<PathBuf>) {
        let mut reads = lock(&self.reads);
        if let Some((last, alone)) = self.file.take() {
            reads.ended(&last, Instant::now(), alone);
        }
        if let Some(file) = file {
            reads.began(&file, Instant::now());
            self.file = Some((file, !self.stopped.still_read()));
        }
    }
}

impl Reads {
    pub(super) fn began(&mut self, path: &Path, now: Instant) {
        self.under_way.push((path.to_path_buf(), now));
    }

    pub(super) fn ended(&mut self, path: &Path, now: Instant, judged: bool) {
        let Some(at) = self.under_way.iter().position(|(p, _)| p == path) else {
            return;
        };
        let (photo, from) = self.under_way.remove(at);
        let warm = *self.warm.get_or_insert(now);
        self.answered = Some(now);
        if !judged || from < warm || now - from < NO_ANSWER {
            return;
        }
        // Reads held up together are one stall.
        let mut stall = Stall {
            photo,
            from,
            until: now,
        };
        self.stalls.retain(|s| {
            let same = s.from < stall.until && stall.from < s.until;
            if same {
                stall.until = stall.until.max(s.until);
                if s.from < stall.from {
                    stall.from = s.from;
                    stall.photo.clone_from(&s.photo);
                }
            }
            !same
        });
        self.stalls.push(stall);
    }

    /// Those of a run that begins at `now`, whose photos `self` read: from the
    /// same source, whose first read is judged too while it is awake.
    pub(super) fn of_run(&self, now: Instant) -> Self {
        let awake = |answered: &Instant| now.saturating_duration_since(*answered) < AWAKE;
        Self {
            warm: self.answered.filter(awake),
            remote: self.remote,
            ..Self::default()
        }
    }

    /// The photo the source is stuck on at `now`, and for how long.
    pub(super) fn stuck_on(&self, now: Instant) -> Option<(String, Duration)> {
        let (path, from) = self.under_way.first()?;
        let waited = now.saturating_duration_since(*from);
        (waited >= NO_ANSWER).then(|| (name(path), waited))
    }

    /// The longest stall of a source that isn't on a network.
    fn longest(&self) -> Option<&Stall> {
        let stalls = (!self.remote).then_some(&self.stalls)?;
        stalls.iter().max_by_key(|s| s.until - s.from)
    }

    /// [`Self::warning`] in a few words.
    pub(super) fn summary(&self) -> Option<String> {
        let longest = self.longest()?;
        let waited = (longest.until - longest.from).as_secs();
        let photo = name(&longest.photo);
        Some(format!(
            "the card may be faulty: it didn't answer for {waited} s at {photo}"
        ))
    }

    /// That the card read may be faulty, with how often it stalled; `None`
    /// while it answers as a card should.
    pub(super) fn warning(&self) -> Option<String> {
        let longest = self.longest()?;
        let waited = (longest.until - longest.from).as_secs();
        let photo = name(&longest.photo);
        let often = match self.stalls.len() {
            1 => format!("This card didn't answer for {waited} s, at or near {photo}."),
            n => format!(
                "This card stopped answering {n} times, for up to {waited} s at or near {photo}."
            ),
        };
        Some(format!("{often} {ADVICE}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn path(name: &str) -> PathBuf {
        Path::new("/card/DCIM").join(name)
    }

    /// `reads` having read its first photo, at `t`.
    fn warm(t: Instant) -> Reads {
        let mut reads = Reads::default();
        reads.began(&path("1.DNG"), t);
        reads.ended(&path("1.DNG"), t, true);
        reads
    }

    #[test]
    fn a_card_that_answers_gets_no_warning() {
        let t = Instant::now();
        let mut reads = Reads::default();
        // A drive waking up.
        reads.began(&path("1.DNG"), t);
        reads.ended(&path("1.DNG"), t + S(11), true);
        reads.began(&path("2.DNG"), t + S(11));
        assert_eq!(reads.stuck_on(t + S(13)), None);
        reads.ended(&path("2.DNG"), t + S(14), true);
        assert_eq!(reads.warning(), None);
    }

    /// The card holds up every read: one stall, at the photo that waited
    /// longest, however the others end.
    #[test]
    fn reads_held_up_together_are_one_stall() {
        let t = Instant::now();
        let mut reads = warm(t);
        for (n, name) in ["2.DNG", "3.DNG", "4.DNG"].iter().enumerate() {
            reads.began(&path(name), t + Duration::from_millis(n as u64));
        }
        assert_eq!(reads.stuck_on(t + S(9)), Some(("2.DNG".to_string(), S(9))));
        assert_eq!(reads.warning(), None, "not over yet");
        for name in ["4.DNG", "2.DNG", "3.DNG"] {
            reads.ended(&path(name), t + S(17), true);
        }
        assert_eq!(reads.stuck_on(t + S(17)), None);
        let warning = reads.warning().unwrap();
        assert!(
            warning.starts_with("This card didn't answer for 17 s, at or near 2.DNG. The card may"),
            "{warning}"
        );
        // Another, later, shorter.
        reads.began(&path("9.DNG"), t + S(30));
        reads.ended(&path("9.DNG"), t + S(38), true);
        let warning = reads.warning().unwrap();
        assert!(
            warning.starts_with(
                "This card stopped answering 2 times, for up to 17 s at or near 2.DNG."
            ),
            "{warning}"
        );
    }

    /// Neither a whole file on a slow reader nor a share is a faulty card.
    #[test]
    fn whole_files_and_shares_are_not_judged() {
        let t = Instant::now();
        let mut reads = warm(t);
        reads.began(&path("2.3FR"), t);
        reads.ended(&path("2.3FR"), t + S(9), false);
        assert_eq!(reads.warning(), None);
        reads.began(&path("3.DNG"), t + S(9));
        reads.ended(&path("3.DNG"), t + S(18), true);
        assert!(reads.warning().is_some() && reads.summary().is_some());
        reads.remote = true;
        assert_eq!((reads.warning(), reads.summary()), (None, None));
        assert!(reads.of_run(t).remote);
    }

    /// The first photo copied is judged when the card was read just before, not
    /// when it can have gone to sleep since.
    #[test]
    fn a_copy_s_first_read_is_judged_while_the_card_is_awake() {
        let t = Instant::now();
        for (pause, judged) in [(2, true), (600, false)] {
            let mut copies = warm(t).of_run(t + S(pause));
            copies.began(&path("1.DNG"), t + S(pause + 1));
            copies.ended(&path("1.DNG"), t + S(pause + 10), true);
            assert_eq!(copies.summary().is_some(), judged, "after {pause} s");
        }
        let mut copies = Reads::default().of_run(t);
        copies.began(&path("1.DNG"), t);
        copies.ended(&path("1.DNG"), t + S(9), true);
        assert_eq!(copies.summary(), None, "it never answered before");
    }

    /// Reads that began together while a drive woke, whichever ends first.
    #[test]
    fn reads_begun_before_the_first_ended_are_not_judged() {
        let t = Instant::now();
        let mut reads = Reads::default();
        for name in ["1.DNG", "2.DNG", "3.DNG"] {
            reads.began(&path(name), t);
        }
        for name in ["2.DNG", "1.DNG", "3.DNG"] {
            reads.ended(&path(name), t + S(7), true);
        }
        assert_eq!(reads.warning(), None);
    }

    /// Stopped workers are seen until each has ended, also those of an earlier
    /// source, whose flag was replaced since.
    #[test]
    fn every_stopped_worker_is_seen_until_it_ends() {
        let (stopped, mut flag) = (Stopped::default(), Arc::default());
        let first: Arc<AtomicBool> = Arc::clone(&flag);
        assert!(!stopped.still_read(), "not stopped yet");
        stopped.stop(&mut flag);
        assert!(first.load(Ordering::Relaxed) && !flag.load(Ordering::Relaxed));
        let second = flag.clone();
        stopped.stop(&mut flag);
        drop(second);
        // Stopped with nothing reading, as when the dialog closes.
        stopped.clone().stop(&mut flag);
        assert!(stopped.still_read(), "the first still reads");
        drop(first);
        assert!(!stopped.still_read());
    }

    /// A copy beside the dialog's last thumbnails isn't judged, one after them is.
    #[test]
    fn a_copy_held_up_by_the_last_thumbnails_is_not_judged() {
        let reads = Arc::new(Mutex::new(Reads::default()));
        let (stopped, mut flag) = (Stopped::default(), Arc::default());
        let thumbnails = Arc::clone(&flag);
        stopped.stop(&mut flag);
        let mut copying = Copying::new(reads.clone(), stopped);
        let mut copy = |name: &str, takes: Duration| {
            copying.reading(Some(path(name)));
            std::thread::sleep(takes);
            copying.reading(None);
        };
        let long = NO_ANSWER + Duration::from_millis(200);
        copy("1.JPG", Duration::ZERO);
        copy("2.JPG", long);
        assert_eq!(lock(&reads).summary(), None);
        drop(thumbnails);
        copy("3.JPG", long);
        let said = lock(&reads).summary().unwrap();
        assert!(said.ends_with("at 3.JPG"), "{said}");
    }

    #[test]
    fn a_read_beside_a_whole_file_is_told_from_one_alone() {
        assert!(!read_whole_meanwhile((3, 3), (3, 3)));
        assert!(read_whole_meanwhile((4, 3), (4, 3)), "under way throughout");
        assert!(read_whole_meanwhile((4, 3), (4, 4)), "ended meanwhile");
        assert!(read_whole_meanwhile((3, 3), (4, 3)), "began meanwhile");
        assert!(read_whole_meanwhile((3, 3), (4, 4)), "began and ended");
    }

    /// Thumbnails of JPEGs, read whole beside the scan, can hold up its reads
    /// for as long on a slow reader.
    #[test]
    fn a_card_with_photos_read_whole_for_their_thumbnails_is_not_judged() {
        let reads = Arc::new(Mutex::new(Reads::default()));
        let listed = Arc::new(OnceLock::from(vec![path("1.DNG"), path("2.JPG")]));
        let slow: FileReader = Arc::new(|path| {
            if path.ends_with("2.JPG") {
                std::thread::sleep(NO_ANSWER + Duration::from_millis(200));
            }
            Err("not read".into())
        });
        let timed = timed(
            slow,
            LensProfiles::default(),
            listed,
            Stopped::default(),
            &reads,
        );
        let _ = timed(&path("1.DNG"));
        let _ = timed(&path("2.JPG"));
        assert_eq!(lock(&reads).warning(), None);
    }
}
