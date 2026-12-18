//! An export's uploads: each file is queued as the export writes it and goes
//! up on one of a few threads, and the export's end waits for them and says
//! how each went.
//!
//! No thread is joined. A stopped delivery's threads see its flag at their
//! next read of the file and take at most [`rawmakase_s3::TransferConfig`]'s
//! timeouts to end; the program's exit ends them at once.
use crate::target::Target;
use crate::upload::{Outcome, upload};
use rawmakase_cancel::Cancel;
use rawmakase_extension::protocol::MAX_LINE;
use rawmakase_extension::protocol::method::{
    ExportBegin, ExportEnd, ExportEnded, ExportFile, FileResult, MAX_DELIVERY_TEXT, MAX_FILE_TEXT,
    Sent,
};
use rawmakase_extension::{Context, ErrorCode, ExportDestination, RemoteError};
use rawmakase_s3::SingleChecksum;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// Files going up at once: enough to fill a line whose round trips are long,
/// few enough that each still moves on a slow one.
const THREADS: usize = 3;
/// After so many files in a row that couldn't reach the server, each tried
/// again, the rest aren't tried: a long export would fail for as long.
const UNREACHABLE: usize = 3;
/// How often the end looks whether the app cancelled it.
const LOOK: Duration = Duration::from_millis(200);
/// How often the end reports while no file finishes, well within the app's 2
/// minutes without news. A hung upload still ends: each of its requests has a
/// timeout.
const NEWS: Duration = Duration::from_secs(15);
/// What the files' results may take of the answer, which is one protocol line:
/// the rest is for its envelope, message and location.
const RESULTS: usize = MAX_LINE - 4096;

/// One target's export destination: its deliveries under way.
pub(crate) struct Destination {
    /// Which target, one of [`SLOTS`](crate::target::SLOTS).
    slot: &'static str,
    open: BTreeMap<String, Delivery>,
}

impl Destination {
    pub(crate) fn new(slot: &'static str) -> Self {
        let open = BTreeMap::new();
        Self { slot, open }
    }
}

/// One export's uploads. Dropped, they stop.
struct Delivery {
    shared: Arc<Shared>,
    /// The keys taken, so that two files of one name (beside originals in
    /// several folders) don't replace each other.
    keys: BTreeSet<String>,
}

impl Drop for Delivery {
    fn drop(&mut self) {
        // With the state held, so no thread is between its look at the flag
        // and its wait.
        let _state = self.shared.lock();
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.changed.notify_all();
    }
}

/// What a delivery's threads and its requests share.
struct Shared {
    target: Target,
    state: Mutex<State>,
    /// A file queued or finished, or the delivery closed or stopped.
    changed: Condvar,
    /// The delivery was stopped, or is over.
    stop: AtomicBool,
}

#[derive(Default)]
struct State {
    /// Files to send, with their keys. To delete one later, also what it was
    /// when the export handed it over.
    waiting: VecDeque<(String, ExportFile, Option<Stamp>)>,
    /// The exported files to delete at the end: those sent.
    delete: Vec<(PathBuf, Option<Stamp>)>,
    /// Files going up now.
    working: usize,
    /// Files that are over, however they went.
    done: usize,
    /// Those that weren't sent, by their place in the export.
    unsent: BTreeMap<u32, (Sent, String)>,
    /// Files in a row that couldn't reach the server.
    unreachable: usize,
    /// No more files come.
    closed: bool,
    /// Why nothing more can be sent, once the storage refused the settings or
    /// stayed out of reach.
    refused: Option<String>,
}

impl Shared {
    /// The state, also after a thread panicked: each change is whole.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for a change, at most `time`.
    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, time)
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Waits `time` before another attempt; false once the delivery stopped or
    /// nothing more can be sent.
    fn pause(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        let mut state = self.lock();
        loop {
            if self.stopped() || state.refused.is_some() {
                return false;
            }
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                return true;
            };
            state = self.wait(state, left);
        }
    }

    /// A thread's work: files until no more come or the delivery stops.
    fn work(&self) {
        let mut state = self.lock();
        while !self.stopped() {
            let Some((key, file, stamp)) = state.waiting.pop_front() else {
                if state.closed {
                    return;
                }
                state = self.wait(state, LOOK);
                continue;
            };
            let outcome = match &state.refused {
                Some(why) => Outcome::Not(Sent::Failed, why.clone()),
                None => {
                    state.working += 1;
                    drop(state);
                    // A panic must not leave the end waiting for this file.
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        upload(
                            &self.target,
                            &key,
                            &file,
                            &token(),
                            Cancel::new(&self.stop),
                            |time| self.pause(time),
                        )
                    }))
                    .unwrap_or_else(|_| {
                        Outcome::Not(Sent::Failed, "the upload stopped unexpectedly".into())
                    });
                    state = self.lock();
                    state.working -= 1;
                    outcome
                }
            };
            state.done += 1;
            state.unreachable = match outcome {
                Outcome::Unreachable(_) => state.unreachable + 1,
                _ => 0,
            };
            match outcome {
                Outcome::Sent if self.target.delete_local => {
                    state.delete.push((file.path, stamp));
                }
                Outcome::Sent => {}
                Outcome::Not(sent, why) => {
                    state.unsent.insert(file.index, (sent, why));
                }
                Outcome::Refused(why) => {
                    state.refused.get_or_insert_with(|| why.clone());
                    state.unsent.insert(file.index, (Sent::Failed, why));
                }
                Outcome::Unreachable(why) => {
                    if state.unreachable >= UNREACHABLE {
                        state.refused.get_or_insert_with(|| why.clone());
                    }
                    state.unsent.insert(file.index, (Sent::Failed, why));
                }
                Outcome::Cancelled => {
                    let why = "stopped".to_string();
                    state.unsent.insert(file.index, (Sent::Skipped, why));
                }
            }
            self.changed.notify_all();
        }
    }
}

/// What tells whether a file is still the one the export wrote: which file
/// it is, where the system says, its size, when it was written, and how it
/// begins. Windows gives a new file the creation time of one just gone from
/// its place, so there the beginning tells them apart.
#[derive(Clone, Debug, PartialEq)]
struct Stamp {
    file: (u64, u64),
    length: u64,
    modified: SystemTime,
    beginning: SingleChecksum,
}

/// How much of a file [`Stamp::beginning`] covers.
const BEGINNING: u64 = 64 * 1024;

impl Stamp {
    /// `None` for what isn't a file, a link among them.
    fn of(path: &Path) -> Option<Self> {
        let file = std::fs::symlink_metadata(path).ok()?;
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            (file.dev(), file.ino())
        };
        #[cfg(windows)]
        let id = (0, std::os::windows::fs::MetadataExt::creation_time(&file));
        #[cfg(not(any(unix, windows)))]
        let id = (0, 0);
        if !file.is_file() {
            return None;
        }
        let mut beginning = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(BEGINNING).read_to_end(&mut beginning))
            .ok()?;
        Some(Self {
            file: id,
            length: file.len(),
            modified: file.modified().ok()?,
            beginning: SingleChecksum::of_bytes(&beginning),
        })
    }
}

/// Deletes the exported `files`, all of them sent, until `stopped`, calling
/// `news` every [`NEWS`]. One that changed since the export wrote it stays.
/// Returns what to say of those that stay.
fn clean_up(
    files: &[(PathBuf, Option<Stamp>)],
    stopped: &dyn Fn() -> bool,
    mut news: impl FnMut(),
) -> Result<Option<String>, RemoteError> {
    let mut kept = 0;
    let mut first = None;
    let mut told = Instant::now();
    for (path, stamp) in files {
        if stopped() {
            return Err(RemoteError::new(ErrorCode::Cancelled, "upload stopped"));
        }
        if told.elapsed() >= NEWS {
            told = Instant::now();
            news();
        }
        let why = match stamp {
            Some(stamp) if Stamp::of(path).as_ref() == Some(stamp) => {
                match std::fs::remove_file(path) {
                    Ok(()) => continue,
                    Err(e) => e.to_string(),
                }
            }
            _ => "it changed since".into(),
        };
        kept += 1;
        first.get_or_insert_with(|| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            format!("{name}: {why}")
        });
    }
    // Stopped as the last one went up, or went: the app says it stopped.
    if stopped() {
        return Err(RemoteError::new(ErrorCode::Cancelled, "upload stopped"));
    }
    Ok(first.map(|first| match kept {
        1 => format!("1 exported file wasn't deleted ({first})"),
        n => format!("{n} exported files weren't deleted ({first})"),
    }))
}

/// A mark for one upload, unlike any other's.
fn token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}-{:x}-{:x}",
        since.as_nanos(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// `text` as one line of at most `max` bytes.
fn line(text: &str, max: usize) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.retain(|c| !c.is_control());
    if line.len() > max {
        let end = (0..=max - '…'.len_utf8())
            .rev()
            .find(|&i| line.is_char_boundary(i))
            .unwrap_or(0);
        line.truncate(end);
        line.push('…');
    }
    line
}

/// How many bytes `value` takes as JSON, where a quote is two.
fn json_length(value: &impl serde::Serialize) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |json| json.len())
}

/// The answer for the files that weren't sent, within `most` bytes: past it,
/// files are still named, without why. `None` when even that doesn't fit.
fn results(unsent: &BTreeMap<u32, (Sent, String)>, most: usize) -> Option<Vec<FileResult>> {
    let mut files: Vec<FileResult> = unsent
        .iter()
        .map(|(&index, &(result, _))| FileResult {
            index,
            result,
            message: None,
            remote_id: None,
            url: None,
        })
        .collect();
    let mut left = most.checked_sub(json_length(&files))?;
    for (file, (_, why)) in files.iter_mut().zip(unsent.values()) {
        let why = line(why, MAX_FILE_TEXT);
        // Its field's name with it, and a comma.
        let Some(rest) = left.checked_sub(json_length(&why) + "\"message\":,".len()) else {
            break;
        };
        left = rest;
        file.message = Some(why);
    }
    Some(files)
}

fn unknown(id: &str) -> RemoteError {
    RemoteError::new(
        ErrorCode::InvalidRequest,
        format!("no delivery {id} has begun"),
    )
}

impl ExportDestination for Destination {
    fn begin(&mut self, cx: &Context, begin: ExportBegin) -> Result<(), RemoteError> {
        let shared = Arc::new(Shared {
            target: Target::new(cx.settings(), self.slot, &begin)?,
            state: Mutex::default(),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let delivery = Delivery {
            shared: shared.clone(),
            keys: BTreeSet::new(),
        };
        let threads = THREADS.min(begin.count.max(1) as usize);
        for n in 0..threads {
            let shared = shared.clone();
            let started = std::thread::Builder::new()
                .name(format!("s3-upload-{n}"))
                .spawn(move || shared.work());
            // One thread sends them all, if more don't start.
            if let Err(e) = started
                && n == 0
            {
                return Err(RemoteError::new(
                    ErrorCode::Unavailable,
                    format!("the upload didn't start: {e}"),
                ));
            }
        }
        self.open.insert(begin.delivery, delivery);
        Ok(())
    }

    fn file(&mut self, _: &Context, file: ExportFile) -> Result<(), RemoteError> {
        let delivery = self
            .open
            .get_mut(&file.delivery)
            .ok_or_else(|| unknown(&file.delivery))?;
        let key = delivery.shared.target.key(&file.name);
        let stamp = match delivery.shared.target.delete_local {
            true => Stamp::of(&file.path),
            false => None,
        };
        let mut state = delivery.shared.lock();
        if delivery.keys.insert(key.clone()) {
            state.waiting.push_back((key, file, stamp));
        } else {
            state.done += 1;
            state.unsent.insert(
                file.index,
                (
                    Sent::Failed,
                    "another photo of this export has the same file name".into(),
                ),
            );
        }
        drop(state);
        delivery.shared.changed.notify_all();
        Ok(())
    }

    fn end(&mut self, cx: &Context, end: ExportEnd) -> Result<ExportEnded, RemoteError> {
        // Out of the open ones at once, so no way out of here leaves it behind:
        // an end that fails is over too, and dropping it stops what still runs.
        let delivery = self
            .open
            .remove(&end.delivery)
            .ok_or_else(|| unknown(&end.delivery))?;
        let shared = delivery.shared.clone();
        let mut state = shared.lock();
        state.closed = true;
        if end.cancelled {
            // What is going up finishes; what still waits isn't begun.
            for (_, file, _) in std::mem::take(&mut state.waiting) {
                state.done += 1;
                let why = "the export was cancelled".to_string();
                state.unsent.insert(file.index, (Sent::Skipped, why));
            }
        }
        shared.changed.notify_all();
        let total = end.files as usize;
        let mut told: Option<(usize, Instant)> = None;
        while !state.waiting.is_empty() || state.working > 0 {
            if cx.is_cancelled() {
                // Unlocked first: dropping the delivery takes the lock.
                drop(state);
                drop(delivery);
                return Err(RemoteError::new(ErrorCode::Cancelled, "upload stopped"));
            }
            let done = state.done;
            if told.is_none_or(|(n, at)| n != done || at.elapsed() >= NEWS) {
                told = Some((done, Instant::now()));
                drop(state);
                cx.progress(
                    Some(done as f64 / total.max(1) as f64),
                    Some(&format!("Uploading: {done} of {total} done")),
                );
                state = shared.lock();
                continue;
            }
            state = shared.wait(state, LOOK);
        }
        let sent = total.saturating_sub(state.unsent.len());
        let Some(files) = results(&state.unsent, RESULTS) else {
            // Naming none would say all were sent.
            let first = state.unsent.values().next();
            let why = first.map_or("", |(_, why)| why.as_str());
            let error = RemoteError::new(
                ErrorCode::TooLarge,
                format!("{} of {total} files weren't sent: {why}", total - sent),
            );
            drop(state);
            drop(delivery);
            return Err(error);
        };
        let sent_files = std::mem::take(&mut state.delete);
        drop(state);
        let kept = clean_up(&sent_files, &|| cx.is_cancelled(), || {
            cx.progress(Some(1.), Some("Deleting the exported files"));
        })?;
        let mut message = format!("Uploaded to {}", shared.target.shown());
        if let Some(kept) = kept {
            message = format!("{message}. {kept}");
        }
        Ok(ExportEnded {
            files,
            message: (sent > 0).then(|| line(&message, MAX_DELIVERY_TEXT)),
            location: None,
        })
    }

    /// Also after an end that failed, which already let it go.
    fn stopped(&mut self, delivery: &str) {
        self.open.remove(delivery);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_line_and_cut_at_a_character() {
        assert_eq!(line("a\n  b\tc", 10), "a b c");
        let cut = line(&"é".repeat(200), MAX_FILE_TEXT);
        assert!(cut.len() <= MAX_FILE_TEXT && cut.ends_with('…'), "{cut}");
    }

    /// A stop ends the deleting wherever it is, and a file put in another's
    /// place, even one that looks the same, isn't the export's.
    #[test]
    fn deleting_stops_when_told_and_keeps_what_is_not_the_exports() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<_> = ["a", "b", "c"]
            .map(|name| {
                let path = dir.path().join(name);
                std::fs::write(&path, name).unwrap();
                (path.clone(), Stamp::of(&path))
            })
            .into();
        let there = || files.iter().filter(|(path, _)| path.exists()).count();
        let error = clean_up(&files, &|| true, || {}).unwrap_err();
        assert_eq!((error.code, there()), (ErrorCode::Cancelled, 3));
        let looks = std::cell::Cell::new(0);
        let after_one = || looks.replace(looks.get() + 1) >= 1;
        clean_up(&files, &after_one, || {}).unwrap_err();
        assert_eq!(there(), 2);

        let (b, stamp) = &files[1];
        let other = dir.path().join("other");
        std::fs::write(&other, "x").unwrap();
        let written = std::fs::File::options().write(true).open(&other).unwrap();
        written
            .set_modified(stamp.as_ref().unwrap().modified)
            .unwrap();
        drop(written);
        std::fs::rename(&other, b).unwrap();
        let kept = clean_up(&files[1..], &|| false, || {}).unwrap();
        assert_eq!(
            kept.as_deref(),
            Some("1 exported file wasn't deleted (b: it changed since)")
        );
        assert_eq!(there(), 1);
    }

    /// Thousands of files still fit the answer, whatever kept them: named,
    /// and with why as far as there is room.
    #[test]
    fn many_results_fit_one_protocol_line() {
        for (count, why) in [
            (8_000, "\"x\" ".repeat(100)),
            (12_000, "already exists in the bucket, not replaced".into()),
            (20_000, "the export was cancelled".into()),
        ] {
            let unsent = (0..count)
                .map(|i| (i, (Sent::Skipped, why.clone())))
                .collect();
            let files = results(&unsent, RESULTS).unwrap();
            assert_eq!(files.len(), count as usize);
            assert!(files[0].message.is_some());
            let answer = ExportEnded {
                files,
                ..Default::default()
            };
            answer.validate().unwrap();
            assert!(json_length(&answer) < MAX_LINE - 2048, "{why}");
        }
        let unsent = (0..40_000)
            .map(|i| (i, (Sent::Failed, String::new())))
            .collect();
        assert_eq!(results(&unsent, RESULTS), None);
    }
}
