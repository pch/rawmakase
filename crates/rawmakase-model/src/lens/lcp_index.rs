//! The imported lens profiles' identities, kept in a file between runs.
//!
//! Matching a photo to the imported profiles reads only each entry's
//! [`Identity`]; the corrections are read from the file of the profile a photo
//! uses. Parsing every file for its identities took 1.9 s for Adobe's 3,024
//! profiles (424 MB of XML), which each command-line run paid and each launch
//! of the app. The index keeps each file's identities, keyed by its path,
//! size and modification time, so a run parses only the files added or
//! changed since the last, and none when nothing changed. An index written by
//! another build, or one that can't be read, is made again.
use super::FileStamp;
use crate::optics::lcp::{Identity, identities, parse};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the index is kept, and the build that may read it: identities are
/// what this build's parser makes of a file.
#[derive(Clone, Debug)]
pub(super) struct IndexAt {
    pub path: PathBuf,
    pub build: String,
}

/// Bumped when the file's layout changes, or what [`parse`] makes an
/// [`Identity`] of: a program embedding the library may pass the same build
/// for every release.
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Index {
    format: u32,
    build: String,
    files: Vec<Record>,
}

/// One profile file as it was read.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    path: PathBuf,
    len: u64,
    /// Its modification time since the Unix epoch, in seconds and nanoseconds.
    modified: (u64, u32),
    /// Its entries' identities; `None` when it didn't parse.
    identities: Option<Vec<Identity>>,
}

fn since_epoch(time: SystemTime) -> Option<(u64, u32)> {
    let d = time.duration_since(UNIX_EPOCH).ok()?;
    Some((d.as_secs(), d.subsec_nanos()))
}

/// The identities of each of `files`, in order: `None` for a file that can't
/// be read or doesn't parse, which [`Library::from_texts`](super::Library)
/// leaves out too. Taken from the index at `at` for a file unchanged since it
/// was written; the others are parsed, side by side, and the index written
/// again when anything changed. A file that can't be read isn't recorded, so
/// it is tried again on the next run; one that doesn't parse is. `dirs` are
/// the folders `files` were listed from: the index keeps what it holds of
/// other folders, as a run with another data folder (the corpus gate's) and
/// the app share one cache folder, and each would otherwise drop the other's.
pub(super) fn identities_of(
    dirs: &[PathBuf],
    files: &[FileStamp],
    at: Option<&IndexAt>,
) -> Vec<Option<Vec<Identity>>> {
    use rayon::prelude::*;
    let ours = |path: &Path| path.parent().is_some_and(|p| dirs.iter().any(|d| d == p));
    let (known, others): (std::collections::HashMap<PathBuf, Record>, Vec<Record>) = {
        let records = at
            .and_then(read)
            .map(|index| index.files)
            .unwrap_or_default();
        let (ours, mut others): (Vec<Record>, Vec<Record>) =
            records.into_iter().partition(|r| ours(&r.path));
        // A folder that is gone (a test's) takes its records with it.
        let mut gone: std::collections::HashMap<PathBuf, bool> = Default::default();
        others.retain(|r| {
            let dir = r.path.parent().unwrap_or(Path::new("")).to_path_buf();
            !*gone.entry(dir).or_insert_with_key(|d| !d.is_dir())
        });
        (
            ours.into_iter().map(|r| (r.path.clone(), r)).collect(),
            others,
        )
    };
    let found: Vec<(Option<Vec<Identity>>, Option<Record>, bool)> = files
        .par_iter()
        .map(|file| {
            let modified = file.modified.and_then(since_epoch);
            if let Some(record) = known.get(&file.path)
                && Some(record.modified) == modified
                && record.len == file.len
            {
                return (record.identities.clone(), Some(record.clone()), false);
            }
            let Ok(text) = std::fs::read_to_string(&file.path) else {
                return (None, None, false);
            };
            let identities = parse(&text).ok().map(|entries| identities(&entries));
            // A path JSON can't hold (not UTF-8) is parsed on each run
            // instead, so the rest still go in the index.
            let record = modified
                .filter(|_| file.path.to_str().is_some())
                .map(|modified| Record {
                    path: file.path.clone(),
                    len: file.len,
                    modified,
                    identities: identities.clone(),
                });
            let recorded = record.is_some();
            (identities, record, recorded)
        })
        .collect();
    if let Some(at) = at {
        // Written again when a file was recorded anew or a record dropped;
        // not for a file that can't be read, which is tried again next run.
        let kept = found
            .iter()
            .filter(|(_, r, new)| r.is_some() && !new)
            .count();
        let changed = found.iter().any(|(_, _, new)| *new) || kept != known.len();
        if changed {
            let files = found
                .iter()
                .filter_map(|(_, r, _)| r.clone())
                .chain(others)
                .collect();
            // Best effort: without an index, the next run parses the files again.
            let _ = write(
                &at.path,
                &Index {
                    format: FORMAT,
                    build: at.build.clone(),
                    files,
                },
            );
        }
    }
    found
        .into_iter()
        .map(|(identities, _, _)| identities)
        .collect()
}

/// The index at `at`, unless it is missing, unreadable or another build's.
fn read(at: &IndexAt) -> Option<Index> {
    let bytes = std::fs::read(&at.path).ok()?;
    let index: Index = serde_json::from_slice(&bytes).ok()?;
    (index.format == FORMAT && index.build == at.build).then_some(index)
}

/// `index` written to `path` whole, in place of what was there: a run reading
/// it meanwhile reads the old one or the new.
fn write(path: &Path, index: &Index) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(index)?)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
