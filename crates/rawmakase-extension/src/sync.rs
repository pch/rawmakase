//! Durable file synchronization for extensions persisting state in their data
//! folder.

use std::fs::File;
use std::io;

/// Makes the contents of `file` durable on disk.
///
/// On Apple platforms, [`File::sync_all`] issues `fcntl(F_FULLFSYNC)`, which
/// macOS's SMB client rejects with `ENOTSUP` (`os error 45`) on shares that do
/// not support full barrier flushes. For `ENOTSUP` alone, this falls back to
/// plain `fsync(2)`, which `smbfs` forwards as an SMB flush; every other error
/// (`EIO`, `ENOSPC`, `EROFS`, `EACCES`, …) is returned unchanged.
pub fn sync_file(file: &File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    return full_or_plain(file.sync_all(), || plain_fsync(file));
    #[cfg(not(target_vendor = "apple"))]
    file.sync_all()
}

#[cfg(target_vendor = "apple")]
fn full_or_plain(result: io::Result<()>, plain: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => plain(),
        synced => synced,
    }
}

#[cfg(target_vendor = "apple")]
fn plain_fsync(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    loop {
        // SAFETY: `file` owns an open file descriptor for the duration of this call.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct TempFile {
        // Declared before `_dir` so the file handle closes before the directory is removed on Windows.
        file: File,
        _dir: TempDir,
    }

    impl TempFile {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let pid = std::process::id();
            let base = std::env::temp_dir();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            for _ in 0..100 {
                let n = COUNTER.fetch_add(1, Ordering::Relaxed);
                let dir = base.join(format!("rawmakase-extension-sync-{tag}-{pid}-{nanos}-{n}"));
                match std::fs::create_dir(&dir) {
                    Ok(()) => {
                        let guard = TempDir(dir);
                        let path = guard.0.join("settings.tmp");
                        let file = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&path)
                            .unwrap();
                        return Self { file, _dir: guard };
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("failed to create test temp dir {}: {err}", dir.display()),
                }
            }
            panic!("failed to allocate unique test temp dir for {tag}");
        }
    }

    #[test]
    fn sync_file_syncs_a_written_file() {
        let mut temp = TempFile::new("sync");
        temp.file.write_all(b"midi settings").unwrap();
        sync_file(&temp.file).unwrap();
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn apple_enotsup_falls_back_to_plain_fsync_and_other_errors_do_not() {
        use std::cell::Cell;

        let mut temp = TempFile::new("plain");
        temp.file.write_all(b"midi settings").unwrap();
        plain_fsync(&temp.file).unwrap();

        let notsup = || Err(io::Error::from_raw_os_error(libc::ENOTSUP));
        let plain_calls = Cell::new(0usize);
        let run_plain = || {
            plain_calls.set(plain_calls.get() + 1);
            plain_fsync(&temp.file)
        };

        // ENOTSUP (45) falls back to plain fsync and succeeds.
        full_or_plain(notsup(), run_plain).unwrap();
        assert_eq!(plain_calls.get(), 1);

        // When plain fsync itself fails, propagate the fallback error, not ENOTSUP.
        let fallback_err = full_or_plain(notsup(), || {
            plain_calls.set(plain_calls.get() + 1);
            Err(io::Error::from_raw_os_error(libc::EIO))
        })
        .unwrap_err();
        assert_eq!(fallback_err.raw_os_error(), Some(libc::EIO));
        assert_eq!(plain_calls.get(), 2);

        // Primary success or any non-ENOTSUP error must never invoke plain fsync.
        full_or_plain(Ok(()), run_plain).unwrap();
        for errno in [
            libc::EACCES,
            libc::EIO,
            libc::ENOSPC,
            libc::EROFS,
            libc::EINVAL,
        ] {
            let err =
                full_or_plain(Err(io::Error::from_raw_os_error(errno)), run_plain).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(errno));
        }
        assert_eq!(plain_calls.get(), 2);
    }
}
