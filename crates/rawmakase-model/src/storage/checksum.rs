//! What a photo's file was, to find it again once it is moved or renamed
//! outside RAWmakase: its size, a quick hash of three blocks for finding
//! candidates cheaply, and the SHA-256 of the whole file, which alone
//! verifies a match.
use super::{FNV_OFFSET, IDENTITY_PREFIX, Identity, fnv1a};
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// How checksums are computed; one stored with another version is read again.
pub const VERSION: i64 = 1;
/// Each of the quick hash's blocks: the start, middle and end of the file.
const BLOCK: u64 = 64 * 1024;
const _: () = assert!(BLOCK == IDENTITY_PREFIX);
/// What the full hash reads between two calls of its `pace`.
pub const CHUNK: usize = 1 << 20;

/// A file's checksum, tied to the version of the file that was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChecksum {
    pub size: u64,
    /// SHA-256 of the size and three 64 KiB blocks, hex.
    pub quick: String,
    /// SHA-256 of the whole file, hex; `None` until it is read.
    pub full: Option<String>,
    /// The version that was read: still current while the file's identity
    /// is the same.
    pub identity: Identity,
}

/// How a read ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Done(T),
    /// The file changed while it was read; nothing it gave is kept.
    Changed,
    /// `pace` asked to stop.
    Cancelled,
}

impl FileChecksum {
    /// The size and quick hash of `path`, without its full hash. `pace` is
    /// given the bytes read, as [`Self::read_full`]'s is.
    pub fn read_quick(path: &Path, mut pace: impl FnMut(usize) -> bool) -> Result<Outcome<Self>> {
        // Scope the open handle so it closes before `pace`, which may block
        // indefinitely while paused, and before `stable`'s fresh open
        // (important on Windows and SMB).
        let (identity, quick, read) = {
            let (_file, identity, quick, read) = open_and_quick(path)?;
            (identity, quick, read)
        };
        if !pace(read + stable_identity_read(identity.size)) {
            return Ok(Outcome::Cancelled);
        }
        stable(path, identity, |identity| Self {
            size: identity.size,
            quick,
            full: None,
            identity,
        })
    }
    /// The whole checksum of `path`, read in [`CHUNK`]s. After each chunk,
    /// `pace` is given the bytes just read and returns whether to go on; it
    /// may wait to limit how fast the file is read.
    pub fn read_full(path: &Path, mut pace: impl FnMut(usize) -> bool) -> Result<Outcome<Self>> {
        // Scope the open handle so it closes before `stable`'s fresh open.
        let (identity, quick, full) = {
            let (mut file, identity, quick, read) = open_and_quick(path)?;
            if !pace(read + stable_identity_read(identity.size)) {
                return Ok(Outcome::Cancelled);
            }
            file.seek(SeekFrom::Start(0))?;
            let mut sha = Sha256::new();
            let mut buffer = vec![0; CHUNK];
            loop {
                let n = read_chunk(&mut file, &mut buffer)?;
                if n == 0 {
                    break;
                }
                sha.update(&buffer[..n]);
                if !pace(n) {
                    return Ok(Outcome::Cancelled);
                }
            }
            (identity, quick, hex(&sha.finalize()))
        };
        stable(path, identity, |identity| Self {
            size: identity.size,
            quick,
            full: Some(full),
            identity,
        })
    }
    /// Whether this was read from the version of the file `identity` names.
    pub fn is_current(&self, identity: &Identity) -> bool {
        self.identity == *identity
    }
}

/// Opens `path` once and reads both its initial [`Identity`] and its quick
/// hash from the same file handle, deriving the identity's prefix hash from the
/// first 64 KiB block already read for the quick hash.
fn open_and_quick(path: &Path) -> Result<(File, Identity, String, usize)> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    let modified_ns = meta.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
    let (quick, prefix_hash, read) = quick_hash(&mut file, size)?;
    let identity = Identity {
        size,
        modified_ns,
        prefix_hash,
    };
    Ok((file, identity, quick, read))
}

/// `make(identity)` if the file at `path` is still the version `identity`
/// names: the same size, modification time and first bytes. Opens `path` fresh
/// (catching atomic replacements) and checks metadata on that handle before
/// reading the prefix bytes.
fn stable<T>(
    path: &Path,
    identity: Identity,
    make: impl FnOnce(Identity) -> T,
) -> Result<Outcome<T>> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    let modified_ns = meta.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
    if size != identity.size || modified_ns != identity.modified_ns {
        return Ok(Outcome::Changed);
    }
    let mut bytes = Vec::new();
    (&mut file).take(IDENTITY_PREFIX).read_to_end(&mut bytes)?;
    let prefix_hash = format!("{:016x}", fnv1a(FNV_OFFSET, &bytes));
    if prefix_hash != identity.prefix_hash {
        return Ok(Outcome::Changed);
    }
    Ok(Outcome::Done(make(identity)))
}

/// What reading a file's identity in [`stable`] reads after the hash pass.
fn stable_identity_read(size: u64) -> usize {
    IDENTITY_PREFIX.min(size) as usize
}

/// Fills `buffer` as far as the file goes; less only at its end.
fn read_chunk(file: &mut File, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(filled)
}

/// SHA-256 of the size and of the blocks at the start, middle and end of a
/// file of `size` bytes, the FNV-1a hex hash of the first block (the file's
/// [`Identity::prefix_hash`]), and the bytes read. The blocks overlap in a
/// file smaller than three blocks; one no larger than a block is its only
/// block.
fn quick_hash(file: &mut File, size: u64) -> Result<(String, String, usize)> {
    let mut sha = Sha256::new();
    sha.update(size.to_le_bytes());
    let block = BLOCK.min(size);
    let mut buffer = vec![0; block as usize];
    let mut starts = vec![0, size / 2 - (size / 2).min(block / 2), size - block];
    starts.dedup();
    let mut prefix_hash = None;
    for &start in &starts {
        file.seek(SeekFrom::Start(start))?;
        anyhow::ensure!(
            read_chunk(file, &mut buffer)? == buffer.len(),
            "The file is shorter than it was"
        );
        if start == 0 {
            prefix_hash = Some(format!("{:016x}", fnv1a(FNV_OFFSET, &buffer)));
        }
        sha.update(&buffer);
    }
    let prefix_hash = prefix_hash.unwrap_or_else(|| format!("{:016x}", fnv1a(FNV_OFFSET, &[])));
    Ok((
        hex(&sha.finalize()),
        prefix_hash,
        buffer.len() * starts.len(),
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dng");
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }
    fn done<T>(read: Outcome<T>) -> T {
        match read {
            Outcome::Done(value) => value,
            _ => panic!("not read"),
        }
    }

    #[test]
    fn the_full_hash_is_the_files_sha256_and_the_quick_hash_agrees() {
        let bytes: Vec<u8> = (0..3 * CHUNK + 17).map(|i| (i * 31 % 251) as u8).collect();
        let (_dir, path) = file(&bytes);
        let full = done(FileChecksum::read_full(&path, |_| true).unwrap());
        assert_eq!(
            full.full.as_deref(),
            Some(hex(&Sha256::digest(&bytes)).as_str())
        );
        assert_eq!(full.size, bytes.len() as u64);
        let quick = done(FileChecksum::read_quick(&path, |_| true).unwrap());
        assert_eq!((&quick.quick, quick.full), (&full.quick, None));
        assert!(full.is_current(&Identity::read(&path).unwrap()));
    }

    #[test]
    fn a_change_outside_the_sampled_blocks_changes_only_the_full_hash() {
        let mut bytes = vec![7u8; 4 * BLOCK as usize];
        let (_dir, a) = file(&bytes);
        // Between the start and middle blocks, and the same size.
        bytes[BLOCK as usize + 10] = 8;
        let (_dir2, b) = file(&bytes);
        let (a, b) = (
            done(FileChecksum::read_full(&a, |_| true).unwrap()),
            done(FileChecksum::read_full(&b, |_| true).unwrap()),
        );
        assert_eq!(a.quick, b.quick);
        assert_ne!(a.full, b.full);
    }

    #[test]
    fn quick_hashes_match_reference_values() {
        // Worked out apart from this code (Python's hashlib): SHA-256 of the
        // size as 8 bytes little-endian, then the blocks.
        let (_dir, small) = file(b"tiny synthetic raw");
        assert_eq!(
            done(FileChecksum::read_quick(&small, |_| true).unwrap()).quick,
            "9beee9b9ee4616893c8914866ad8fff1fcce147ef391f86deec352f36bab2deb"
        );
        let bytes: Vec<u8> = (0..300_000).map(|i| (i * 31 % 251) as u8).collect();
        let (_dir, large) = file(&bytes);
        assert_eq!(
            done(FileChecksum::read_quick(&large, |_| true).unwrap()).quick,
            "ff49b88ab02bd87d11a736b5d2c6b4869523ac70622fe32caeeaa833c77b5031"
        );
    }

    #[test]
    fn the_quick_hash_reports_what_it_read() {
        let (_dir, small) = file(b"tiny synthetic raw");
        let mut read = 0;
        done(
            FileChecksum::read_quick(&small, |n| {
                read += n;
                true
            })
            .unwrap(),
        );
        // The quick block (which also supplies the initial identity prefix)
        // and the post-read stability identity check.
        assert_eq!(read, 2 * 18);
        let (_dir, large) = file(&vec![0u8; 300_000]);
        let mut read = 0;
        done(
            FileChecksum::read_quick(&large, |n| {
                read += n;
                true
            })
            .unwrap(),
        );
        assert_eq!(read, 4 * BLOCK as usize);
    }

    #[test]
    fn small_and_empty_files_have_checksums() {
        for bytes in [&b""[..], b"x", b"tiny synthetic raw"] {
            let (_dir, path) = file(bytes);
            let expected_identity = Identity::read(&path).unwrap();
            let quick = done(FileChecksum::read_quick(&path, |_| true).unwrap());
            assert_eq!(quick.identity, expected_identity);
            let full = done(FileChecksum::read_full(&path, |_| true).unwrap());
            assert_eq!(full.identity, expected_identity);
            assert_eq!(full.full.unwrap(), hex(&Sha256::digest(bytes)));
        }
    }

    #[test]
    fn pace_sees_every_chunk_and_can_stop_the_read() {
        let (_dir, path) = file(&vec![1u8; 2 * CHUNK + 5]);
        let mut seen = Vec::new();
        done(
            FileChecksum::read_full(&path, |n| {
                seen.push(n);
                true
            })
            .unwrap(),
        );
        assert_eq!(seen, [4 * BLOCK as usize, CHUNK, CHUNK, 5]);
        let mut chunks = 0;
        let read = FileChecksum::read_full(&path, |_| {
            chunks += 1;
            false
        })
        .unwrap();
        assert_eq!((read, chunks), (Outcome::Cancelled, 1));
        assert!(matches!(
            FileChecksum::read_quick(&path, |_| false).unwrap(),
            Outcome::Cancelled
        ));
    }

    #[test]
    fn a_file_changed_during_the_read_gives_nothing() {
        let (_dir, path) = file(&vec![1u8; 2 * CHUNK]);
        let mut first = true;
        let read = FileChecksum::read_full(&path, |_| {
            // After the quick hash: same size, other content and time.
            if std::mem::take(&mut first) {
                return true;
            }
            std::fs::write(&path, vec![2u8; 2 * CHUNK]).unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(later)
                .unwrap();
            true
        })
        .unwrap();
        assert_eq!(read, Outcome::Changed);
    }

    #[test]
    fn read_quick_drops_file_handle_before_pace() {
        let (_dir, path) = file(&vec![1u8; 2 * BLOCK as usize]);
        // Removing the file inside `pace` succeeds on every OS (including
        // Windows, where an open handle would fail with sharing violation)
        // and causes `stable()` to fail cleanly rather than holding the fd
        // open across an unbounded pause.
        let res = FileChecksum::read_quick(&path, |_| {
            std::fs::remove_file(&path).unwrap();
            true
        });
        assert!(res.is_err());
    }
}
