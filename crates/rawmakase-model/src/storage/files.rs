use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, PersistError};

/// What persisting does when the destination already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replace {
    Overwrite,
    /// Fail instead, even if another writer creates the file meanwhile.
    NoClobber,
}
/// Writes `path` whole or not at all: `write` fills a temporary file beside
/// it, which is synced and renamed over it, and the folder is synced.
pub fn write_atomic(
    path: &Path,
    replace: Replace,
    write: impl FnOnce(&mut NamedTempFile) -> Result<()>,
) -> Result<()> {
    persist(stage(parent_dir(path), write)?, path, replace)
}
/// A synced temporary file in `dir` holding what `write` wrote, for
/// [`persist`] to put in place later.
pub fn stage(
    dir: &Path,
    write: impl FnOnce(&mut NamedTempFile) -> Result<()>,
) -> Result<NamedTempFile> {
    let mut file = staging_file(dir)?;
    write(&mut file)?;
    sync_file(file.as_file())?;
    Ok(file)
}
/// An empty temporary file in `dir`, for a file to be renamed into place there.
///
/// Its name doesn't start with a dot: iCloud Drive sets the hidden flag on dot
/// files in a synced folder, and the flag stays when the file is renamed, so
/// the finished file would be hidden in Finder (#1084). The `.partial`
/// extension keeps it out of imports and watched folders.
pub fn staging_file(dir: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix("rawmakase-")
        .suffix(".partial")
        .tempfile_in(dir)
}
/// Renames a file from [`stage`] to `path`, in the same folder, durably.
pub fn persist(staged: NamedTempFile, path: &Path, replace: Replace) -> Result<()> {
    match replace {
        Replace::Overwrite => staged.persist(path),
        Replace::NoClobber => persist_noclobber(staged, path),
    }
    .map_err(|e| match e.error.kind() {
        // Another writer took the name since the caller looked: the
        // destination exists, as it would have when the caller looked.
        io::ErrorKind::AlreadyExists if replace == Replace::NoClobber => {
            crate::error::Exists::from_error(e.error.into()).into()
        }
        _ => anyhow::Error::from(e.error),
    })?;
    sync_dir(parent_dir(path))
}
/// [`NamedTempFile::persist_noclobber`], also on drives that support neither
/// an exclusive rename nor hard links: exFAT on macOS refuses both with
/// ENOTSUP. There the staged file is copied into a file created only if no
/// file had the name, so it is never replaced; but a crash while copying
/// leaves that file partly written.
pub fn persist_noclobber(staged: NamedTempFile, path: &Path) -> Result<fs::File, PersistError> {
    or_claim(staged.persist_noclobber(path), path)
}
/// Moves `from` to `to` unless a file has that name, as [`persist_noclobber`].
pub fn rename_noclobber(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => {}
        Err(e) if unsupported(&e) => {
            let _ = claim(from, to)?;
        }
        Err(e) => return Err(e),
    }
    // `to` is in place; a leftover `from` is only clutter.
    let _ = fs::remove_file(from);
    Ok(())
}
/// `attempt`, or when the volume could not make it, the same by [`claim`].
fn or_claim(
    attempt: Result<fs::File, PersistError>,
    path: &Path,
) -> Result<fs::File, PersistError> {
    match attempt {
        // Dropping the staged file deletes it.
        Err(e) if unsupported(&e.error) => {
            claim(e.file.path(), path).map_err(|error| PersistError {
                error,
                file: e.file,
            })
        }
        attempt => attempt,
    }
}
/// A copy of `from` at `to`, made only if no file had that name. Renaming
/// over an empty file made first would replace whatever another writer put
/// there meanwhile.
fn claim(from: &Path, to: &Path) -> io::Result<fs::File> {
    let mut source = fs::File::open(from)?;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(to)?;
    match io::copy(&mut source, &mut file).and_then(|_| sync_file(&file)) {
        Ok(()) => Ok(file),
        Err(e) => {
            remove_if_still(file, to);
            Err(e)
        }
    }
}
/// Deletes `path` if it is still `file`, rather than one another writer put
/// in its place. Nothing deletes a path only if it is a given file, so a
/// writer replacing it between the check and the deletion still loses its
/// file; keeping ours instead would leave a truncated photo under the name
/// whenever a drive fills up or is unplugged mid-copy.
fn remove_if_still(file: fs::File, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let same = match (file.metadata(), fs::symlink_metadata(path)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        };
        if !same {
            return;
        }
    }
    #[cfg_attr(target_arch = "wasm32", allow(clippy::drop_non_drop))]
    drop(file);
    let _ = fs::remove_file(path);
}
/// Whether `e` says the volume cannot do what was asked, rather than that it
/// failed.
fn unsupported(e: &io::Error) -> bool {
    // macOS's ENOTSUP has no ErrorKind of its own.
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::ENOTSUP) {
        return true;
    }
    // ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED: what Windows answers
    // a hard link with on FAT and exFAT.
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(1 | 50)) {
        return true;
    }
    e.kind() == io::ErrorKind::Unsupported
}
pub fn atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    fs::create_dir_all(parent_dir(path))?;
    write_atomic(path, Replace::Overwrite, |f| {
        serde_json::to_writer_pretty(&mut *f, value)?;
        Ok(f.write_all(b"\n")?)
    })
}
/// The JSON at `path`, or the default when it is missing or unreadable.
pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
/// Makes the contents of `file` durable on disk.
///
/// On Apple platforms, [`fs::File::sync_all`] issues `fcntl(F_FULLFSYNC)`,
/// which macOS's SMB client rejects with `ENOTSUP` (`os error 45`) on shares
/// that do not support full barrier flushes. For `ENOTSUP` alone, this falls
/// back to plain `fsync(2)`, which `smbfs` forwards as an SMB flush; every
/// other error (`EIO`, `ENOSPC`, `EROFS`, `EACCES`, …) is returned unchanged.
pub fn sync_file(file: &fs::File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    return full_or_plain(run_full_sync(file), || run_plain_sync(file));
    #[cfg(not(target_vendor = "apple"))]
    run_full_sync(file)
}

#[cfg(target_vendor = "apple")]
fn full_or_plain(result: io::Result<()>, plain: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::NOTSUP.raw_os_error()) => plain(),
        synced => synced,
    }
}

fn run_full_sync(file: &fs::File) -> io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    return sync_faults::run_full(file);
    #[cfg(not(any(test, feature = "test-support")))]
    file.sync_all()
}

#[cfg(target_vendor = "apple")]
fn run_plain_sync(file: &fs::File) -> io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    return sync_faults::run_plain(file, plain_fsync);
    #[cfg(not(any(test, feature = "test-support")))]
    plain_fsync(file)
}

#[cfg(target_vendor = "apple")]
fn plain_fsync(file: &fs::File) -> io::Result<()> {
    loop {
        match rustix::fs::fsync(file) {
            Ok(()) => return Ok(()),
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(io::Error::from(e)),
        }
    }
}

/// Thread-local fault injection for [`sync_file`], for tests verifying
/// macOS SMB `F_FULLFSYNC` fallback and fatal sync error handling.
#[cfg(any(test, feature = "test-support"))]
pub mod sync_faults {
    use std::cell::{Cell, RefCell};
    use std::io;

    /// Fault injected into [`super::sync_file`] on the current thread.
    #[derive(Clone, Copy, Debug)]
    pub struct SyncFault {
        /// Raw OS errno returned by the primary `sync_all` step, if any.
        pub full_errno: Option<i32>,
        /// Raw OS errno returned by the Apple plain `fsync` fallback, if any.
        pub plain_errno: Option<i32>,
    }

    /// Call counts recorded by [`with_sync_fault`] on the current thread.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct SyncCalls {
        /// Number of times `sync_file` attempted the primary full sync.
        pub full: usize,
        /// Number of times `sync_file` invoked the Apple plain `fsync` fallback.
        pub plain: usize,
    }

    thread_local! {
        static FAULT: Cell<Option<SyncFault>> = const { Cell::new(None) };
        static CALLS: RefCell<SyncCalls> = RefCell::new(SyncCalls::default());
    }

    /// Runs `f` on the current thread with `fault` injected into
    /// [`super::sync_file`], returning `f`'s result and the recorded call counts.
    pub fn with_sync_fault<T>(fault: SyncFault, f: impl FnOnce() -> T) -> (T, SyncCalls) {
        struct Reset(Option<SyncFault>, SyncCalls);
        impl Drop for Reset {
            fn drop(&mut self) {
                FAULT.with(|c| c.set(self.0));
                CALLS.with(|c| *c.borrow_mut() = self.1);
            }
        }
        let prev_fault = FAULT.with(|c| c.replace(Some(fault)));
        let prev_calls = CALLS.with(|c| c.replace(SyncCalls::default()));
        let _guard = Reset(prev_fault, prev_calls);
        let out = f();
        let calls = CALLS.with(|c| *c.borrow());
        (out, calls)
    }

    pub(super) fn run_full(file: &std::fs::File) -> io::Result<()> {
        CALLS.with(|c| c.borrow_mut().full += 1);
        if let Some(errno) = FAULT.with(|c| c.get().and_then(|f| f.full_errno)) {
            return Err(io::Error::from_raw_os_error(errno));
        }
        file.sync_all()
    }

    #[cfg(target_vendor = "apple")]
    pub(super) fn run_plain(
        file: &std::fs::File,
        real: impl FnOnce(&std::fs::File) -> io::Result<()>,
    ) -> io::Result<()> {
        CALLS.with(|c| c.borrow_mut().plain += 1);
        if let Some(errno) = FAULT.with(|c| c.get().and_then(|f| f.plain_errno)) {
            return Err(io::Error::from_raw_os_error(errno));
        }
        real(file)
    }
}

/// Makes a rename into `dir` durable. Unix only: Windows cannot open a folder
/// as a file, and NTFS journals the rename itself.
pub fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    sync_file(&fs::File::open(dir)?)?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}
pub fn list_raws(path: &Path) -> Result<Vec<PathBuf>> {
    let dir = if path.is_dir() {
        path
    } else {
        parent_dir(path)
    };
    let mut files = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_raw(p) && p.is_file())
        .collect::<Vec<_>>();
    files.sort();
    Ok(files)
}
/// Camera RAW extensions RAWmakase opens as RAW files, lower case.
pub(super) const RAW_EXTENSIONS: [&str; 28] = [
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "fff", "gpr", "iiq", "k25", "kdc",
    "mef", "mos", "mrw", "nef", "nrw", "orf", "pef", "raf", "raw", "rw2", "rwl", "sr2", "srf",
    "srw", "x3f",
];
/// Dot files, including the "._NAME" AppleDouble files macOS writes next to
/// every file on exFAT/FAT drives; they share the photo's extension but are
/// only metadata.
pub fn is_hidden(p: &Path) -> bool {
    p.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}
pub fn is_raw(p: &Path) -> bool {
    !is_hidden(p)
        && p.extension()
            .and_then(|v| v.to_str())
            .is_some_and(|v| RAW_EXTENSIONS.iter().any(|ext| v.eq_ignore_ascii_case(ext)))
}

/// A bare filename is relative to the current directory, not an empty directory.
pub fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    /// The file managers' thumbnailer (packaging/linux/rawmakase.thumbnailer)
    /// lists, by shared-mime-info's names, every RAW the decoders open, and
    /// nothing else: a RAW extension added here without its MIME type, or one
    /// listed there that RAWmakase doesn't open, fails.
    #[test]
    fn the_thumbnailer_lists_every_raw_type_it_opens() {
        // shared-mime-info's type for each extension (freedesktop.org.xml),
        // `None` for the RAWs left out: Sigma's Foveon X3Fs, which RAWmakase
        // doesn't decode (README), and GoPro's GPRs, which it doesn't decode
        // either and have no type.
        const TYPES: [(&str, Option<&str>); 28] = [
            ("3fr", Some("image/x-hasselblad-3fr")),
            ("arw", Some("image/x-sony-arw")),
            ("cr2", Some("image/x-canon-cr2")),
            ("cr3", Some("image/x-canon-cr3")),
            ("crw", Some("image/x-canon-crw")),
            ("dcr", Some("image/x-kodak-dcr")),
            ("dng", Some("image/x-adobe-dng")),
            ("erf", Some("image/x-epson-erf")),
            ("fff", Some("image/x-hasselblad-fff")),
            ("gpr", None),
            ("iiq", Some("image/x-phaseone-iiq")),
            ("k25", Some("image/x-kodak-k25")),
            ("kdc", Some("image/x-kodak-kdc")),
            ("mef", Some("image/x-mamiya-mef")),
            ("mos", Some("image/x-leaf-mos")),
            ("mrw", Some("image/x-minolta-mrw")),
            ("nef", Some("image/x-nikon-nef")),
            ("nrw", Some("image/x-nikon-nrw")),
            ("orf", Some("image/x-olympus-orf")),
            ("pef", Some("image/x-pentax-pef")),
            ("raf", Some("image/x-fuji-raf")),
            ("raw", Some("image/x-panasonic-rw")),
            ("rw2", Some("image/x-panasonic-rw2")),
            // Leica's RWL is a Panasonic RW2 by another name.
            ("rwl", Some("image/x-panasonic-rw2")),
            ("sr2", Some("image/x-sony-sr2")),
            ("srf", Some("image/x-sony-srf")),
            ("srw", Some("image/x-samsung-srw")),
            ("x3f", None),
        ];
        let mut extensions: Vec<&str> = TYPES.iter().map(|(e, _)| *e).collect();
        extensions.sort_unstable();
        let mut raws = super::RAW_EXTENSIONS.to_vec();
        raws.sort_unstable();
        assert_eq!(
            extensions, raws,
            "a RAW extension without its MIME type here"
        );
        let mut wanted: Vec<&str> = TYPES.iter().filter_map(|(_, t)| *t).collect();
        wanted.sort_unstable();
        wanted.dedup();
        let entry = std::fs::read_to_string(
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../packaging/linux/rawmakase.thumbnailer"),
        )
        .unwrap();
        let mut listed: Vec<&str> = entry
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .expect("a MimeType line")
            .split(';')
            .filter(|t| !t.is_empty())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, wanted);
        assert_eq!(entry.lines().next(), Some("[Thumbnailer Entry]"));
        assert!(
            entry
                .lines()
                .any(|l| l == "Exec=rawmakase thumbnail --size %s %i %o"),
            "{entry}"
        );
    }
    use super::*;
    /// A file another writer put at the name before a staged one is kept is
    /// left alone, and the refusal says the destination exists.
    #[test]
    fn keeping_a_file_where_one_appeared_meanwhile_is_refused_as_existing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("out.jpg");
        let staged = staging_file(dir.path())?;
        fs::write(&path, b"theirs")?;
        let e = persist(staged, &path, Replace::NoClobber).unwrap_err();
        assert!(e.is::<crate::error::Exists>(), "{e:#}");
        assert_eq!(fs::read(&path)?, b"theirs");
        Ok(())
    }
    #[test]
    fn a_raw_is_known_by_its_extension_in_any_case_unless_hidden() {
        for name in ["A.NEF", "a.nef", "A.Nef", "dir.x/B.DNG", "C.cr3", "D.X3F"] {
            assert!(is_raw(Path::new(name)), "{name}");
        }
        for name in [
            "A.jpg",
            "A.JPEG",
            "A.png",
            "A.tif",
            "A.TIFF",
            "A.xmp",
            "A.ori",
            "A.heic",
            "A.webp",
            "NEF",
            "A.",
            ".A.NEF",
            "._A.NEF",
            "dir/._A.NEF",
        ] {
            assert!(!is_raw(Path::new(name)), "{name}");
        }
    }
    /// A volume that, like exFAT on macOS, can neither rename exclusively nor
    /// link: the publish it refuses.
    #[cfg(unix)]
    fn refused(file: NamedTempFile) -> Result<fs::File, PersistError> {
        Err(PersistError {
            error: io::Error::from_raw_os_error(libc::ENOTSUP),
            file,
        })
    }
    #[cfg(unix)]
    fn staged(dir: &Path, bytes: &[u8]) -> NamedTempFile {
        stage(dir, |f| Ok(f.write_all(bytes)?)).unwrap()
    }
    #[cfg(unix)]
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            // Without the "._" files macOS keeps beside each file on exFAT.
            .filter(|n| !n.starts_with("._"))
            .collect();
        names.sort();
        names
    }
    /// iCloud Drive marks a dot file in a synced folder hidden, and renaming keeps the
    /// flag, so a file staged as a dot file can land hidden (#1084).
    #[test]
    fn a_staged_file_is_not_a_dot_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = stage(dir.path(), |f| Ok(f.write_all(b"x")?)).unwrap();
        assert!(!is_hidden(file.path()), "{}", file.path().display());
    }
    #[test]
    #[cfg(unix)]
    fn a_volume_without_exclusive_rename_still_gets_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        or_claim(refused(staged(dir.path(), b"photo")), &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"photo");
        assert_eq!(names(dir.path()), ["out.jpg"]);
    }
    #[test]
    #[cfg(unix)]
    fn a_volume_without_exclusive_rename_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        fs::write(&path, b"previous").unwrap();
        let e = or_claim(refused(staged(dir.path(), b"photo")), &path).unwrap_err();
        assert_eq!(e.error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        // The staged file comes back whole, for a caller to publish elsewhere.
        assert_eq!(fs::read(e.file.path()).unwrap(), b"photo");
        let other = dir.path().join("out-2.jpg");
        persist_noclobber(e.file, &other).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"photo");
        assert_eq!(names(dir.path()), ["out-2.jpg", "out.jpg"]);
    }
    #[test]
    #[cfg(unix)]
    fn a_failure_other_than_unsupported_is_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        let attempt = Err(PersistError {
            error: io::Error::from(io::ErrorKind::PermissionDenied),
            file: staged(dir.path(), b"photo"),
        });
        let e = or_claim(attempt, &path).unwrap_err();
        assert_eq!(e.error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!path.exists());
    }
    #[test]
    #[cfg(unix)]
    fn a_failed_claim_leaves_no_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        let missing = dir.path().join("gone");
        let e = claim(&missing, &path).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(names(dir.path()).is_empty());
    }
    #[test]
    #[cfg(unix)]
    fn a_failed_claim_never_deletes_what_another_writer_put_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        let ours = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        // Another writer replaces the claimed file before ours is cleaned up.
        let theirs = dir.path().join("theirs");
        fs::write(&theirs, b"theirs").unwrap();
        fs::rename(&theirs, &path).unwrap();
        remove_if_still(ours, &path);
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
        // Our own file, still in place, goes.
        fs::remove_file(&path).unwrap();
        let ours = fs::File::create(&path).unwrap();
        remove_if_still(ours, &path);
        assert!(!path.exists());
    }
    #[test]
    fn a_path_is_moved_only_to_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"previous").unwrap();
        let e = rename_noclobber(&from, &to).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"previous");
        fs::remove_file(&to).unwrap();
        rename_noclobber(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
    }
    #[test]
    fn every_listed_raw_extension_is_lower_case_and_listed_once() {
        for ext in RAW_EXTENSIONS {
            assert_eq!(ext, ext.to_ascii_lowercase());
            assert_eq!(RAW_EXTENSIONS.iter().filter(|e| **e == ext).count(), 1);
            assert!(is_raw(Path::new(&format!(
                "A.{}",
                ext.to_ascii_uppercase()
            ))));
        }
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn sync_file_falls_back_to_plain_fsync_only_on_enotsup() {
        use sync_faults::{SyncFault, with_sync_fault};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.dat");
        let file = fs::File::create(&path).unwrap();

        // ENOTSUP (os error 45) falls back to plain fsync and succeeds.
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: None,
            },
            || sync_file(&file),
        );
        assert!(res.is_ok(), "{res:?}");
        assert_eq!(calls.full, 1);
        assert_eq!(calls.plain, 1);

        // When the plain fsync fallback itself fails, propagate the fallback error.
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: Some(libc::EIO),
            },
            || sync_file(&file),
        );
        assert_eq!(res.unwrap_err().raw_os_error(), Some(libc::EIO));
        assert_eq!(calls.full, 1);
        assert_eq!(calls.plain, 1);

        // Non-ENOTSUP errors propagate immediately without invoking fallback.
        for errno in [
            libc::EIO,
            libc::ENOSPC,
            libc::EROFS,
            libc::EACCES,
            libc::EINVAL,
        ] {
            let (res, calls) = with_sync_fault(
                SyncFault {
                    full_errno: Some(errno),
                    plain_errno: None,
                },
                || sync_file(&file),
            );
            assert_eq!(
                res.unwrap_err().raw_os_error(),
                Some(errno),
                "errno {errno}"
            );
            assert_eq!(calls.full, 1, "errno {errno}");
            assert_eq!(calls.plain, 0, "errno {errno} must not invoke fallback");
        }
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn write_atomic_and_sync_dir_handle_enotsup_and_clean_up_on_fatal_errors() {
        use sync_faults::{SyncFault, with_sync_fault};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("settings.json");

        // ENOTSUP succeeds via plain fsync for both file and directory sync, leaving no .partial.
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: None,
            },
            || write_atomic(&target, Replace::Overwrite, |f| Ok(f.write_all(b"v1")?)),
        );
        assert!(res.is_ok(), "{res:?}");
        assert!(calls.full >= 2 && calls.plain == calls.full, "{calls:?}");
        assert_eq!(fs::read(&target).unwrap(), b"v1");
        assert_eq!(names(dir.path()), ["settings.json"]);

        // Non-ENOTSUP error (ENOSPC) fails fatally without fallback, keeps existing file, no .partial.
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOSPC),
                plain_errno: None,
            },
            || write_atomic(&target, Replace::Overwrite, |f| Ok(f.write_all(b"v2")?)),
        );
        assert!(res.is_err());
        assert_eq!(calls.plain, 0);
        assert_eq!(fs::read(&target).unwrap(), b"v1");
        assert_eq!(names(dir.path()), ["settings.json"]);

        // Fallback failure (EIO) fails fatally, keeps existing file, leaves no .partial.
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: Some(libc::EIO),
            },
            || write_atomic(&target, Replace::Overwrite, |f| Ok(f.write_all(b"v3")?)),
        );
        assert!(res.is_err());
        assert_eq!(calls.plain, 1);
        assert_eq!(fs::read(&target).unwrap(), b"v1");
        assert_eq!(names(dir.path()), ["settings.json"]);

        // claim() path (persist_noclobber fallback on SMB/exFAT) also succeeds on ENOTSUP
        // and cleans up on fatal sync failure.
        let claimed = dir.path().join("claimed.jpg");
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: None,
            },
            || or_claim(refused(staged(dir.path(), b"photo")), &claimed),
        );
        assert!(res.is_ok(), "{res:?}");
        assert!(calls.plain >= 2, "{calls:?}");
        assert_eq!(fs::read(&claimed).unwrap(), b"photo");

        let failed_claim = dir.path().join("failed-claim.jpg");
        let staged_ok = staged(dir.path(), b"photo");
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::EIO),
                plain_errno: None,
            },
            || or_claim(refused(staged_ok), &failed_claim),
        );
        assert_eq!(res.unwrap_err().error.raw_os_error(), Some(libc::EIO));
        assert_eq!(calls.plain, 0);
        assert!(!failed_claim.exists());
        assert_eq!(names(dir.path()), ["claimed.jpg", "settings.json"]);
    }

    #[test]
    fn sync_file_and_write_atomic_propagate_fatal_sync_error_and_clean_up() {
        use sync_faults::{SyncFault, with_sync_fault};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.dat");
        let file = fs::File::create(&path).unwrap();
        sync_file(&file).unwrap();
        sync_dir(dir.path()).unwrap();

        let target = dir.path().join("atomic.dat");
        fs::write(&target, b"before").unwrap();
        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(5),
                plain_errno: None,
            },
            || write_atomic(&target, Replace::Overwrite, |f| Ok(f.write_all(b"after")?)),
        );
        assert!(res.is_err());
        assert_eq!(calls.full, 1);
        assert_eq!(calls.plain, 0);
        assert_eq!(fs::read(&target).unwrap(), b"before");
        let partials: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
            .collect();
        assert!(partials.is_empty(), "{partials:?}");
    }
}
