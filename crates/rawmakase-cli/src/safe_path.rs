//! Safe local-path input and output opening under explicit allow-listed roots.
//!
//! Server mode never opens arbitrary local paths. Every local input is opened
//! under an explicit `--allow-root` directory, refusing path traversal (`..`),
//! non-regular files, and symlinks at any intermediate directory component or
//! final file. On Unix, components are traversed step by step via `openat`
//! with `O_NOFOLLOW` so a concurrent rename/symlink swap cannot redirect the
//! open (TOCTOU-safe). The opened [`File`] handle and its file identity are
//! carried by the captured job so execution reads directly from the captured
//! handle instead of re-opening the user-supplied path.
use anyhow::{Context, Result, anyhow, bail, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_fs::{EntryKind, FileId};
use rawmakase_model::storage::{self, Identity};
use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Explicit allow-listed directory roots for local file inputs or outputs.
#[derive(Clone, Debug, Default)]
pub struct AllowedRoots {
    /// Pairs of `(configured_root, canonical_root)` in registration order.
    roots: Vec<(PathBuf, PathBuf)>,
}

impl AllowedRoots {
    /// Creates an empty allow-list (refuses every local path).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Validates and canonicalizes each directory in `dirs`.
    pub fn from_dirs(dirs: &[PathBuf]) -> Result<Self> {
        let mut roots = Vec::with_capacity(dirs.len());
        for dir in dirs {
            let meta = std::fs::metadata(dir)
                .with_context(|| format!("allow-root {:?} cannot be read", dir.display()))?;
            ensure!(
                meta.is_dir(),
                "allow-root {:?} is not a directory",
                dir.display()
            );
            let canonical = std::fs::canonicalize(dir).with_context(|| {
                format!("allow-root {:?} cannot be canonicalized", dir.display())
            })?;
            roots.push((dir.clone(), canonical));
        }
        Ok(Self { roots })
    }

    /// Whether no roots are configured.
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// Canonical paths of the configured roots.
    pub fn canonical_roots(&self) -> impl Iterator<Item = &Path> {
        self.roots.iter().map(|(_, c)| c.as_path())
    }

    /// Resolves `requested` against the allow-list into `(canonical_root, normal_components)`.
    ///
    /// Rejects empty allow-lists, paths outside every root, `..`, `.`, and
    /// empty component lists (pointing at the root directory itself).
    fn resolve_components(&self, requested: &Path) -> Result<(&Path, Vec<std::ffi::OsString>)> {
        ensure!(
            !self.roots.is_empty(),
            "local paths are disabled (no --allow-root configured)"
        );
        // Reject any `..` or `.` anywhere in the requested path before matching
        // against roots so `root/sub/../other` is never silently normalized.
        for comp in requested.components() {
            match comp {
                Component::ParentDir => {
                    bail!(
                        "path {:?} contains forbidden parent traversal ('..')",
                        requested.display()
                    );
                }
                Component::CurDir => {
                    bail!(
                        "path {:?} contains forbidden '.' segment",
                        requested.display()
                    );
                }
                Component::RootDir | Component::Prefix(_) | Component::Normal(_) => {}
            }
        }

        let matched = if requested.is_absolute() {
            self.roots.iter().find_map(|(raw, canonical)| {
                requested
                    .strip_prefix(canonical)
                    .or_else(|_| requested.strip_prefix(raw))
                    .ok()
                    .map(|rel| (canonical.as_path(), rel))
            })
        } else if self.roots.len() == 1 {
            Some((self.roots[0].1.as_path(), requested))
        } else {
            bail!(
                "relative path {:?} is ambiguous when multiple roots are configured; pass an absolute path under an allowed root",
                requested.display()
            );
        };

        let Some((root, rel)) = matched else {
            bail!(
                "path {:?} is outside all allow-listed roots",
                requested.display()
            );
        };
        let mut parts = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(name) => parts.push(name.to_os_string()),
                _ => bail!(
                    "path {:?} contains invalid path component below allowed root",
                    requested.display()
                ),
            }
        }
        ensure!(
            !parts.is_empty(),
            "path {:?} points to an allowed root directory, not a file",
            requested.display()
        );
        Ok((root, parts))
    }

    /// Safely opens an existing regular file under one of the allow-listed
    /// roots, refusing symlinks at every intermediate directory component and
    /// at the file itself.
    pub fn open_input(&self, requested: &Path) -> Result<OpenedLocalFile> {
        let (root, parts) = self.resolve_components(requested)?;
        let mut file = open_regular_nofollow(root, &parts)?;
        let file_id = rawmakase_fs::handle_id(&file).ok();
        let identity = Identity::from_file(&mut file)
            .with_context(|| format!("reading identity of {:?}", requested.display()))?;
        let mut resolved_path = root.to_path_buf();
        for part in &parts {
            resolved_path.push(part);
        }
        let extension = resolved_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        Ok(OpenedLocalFile {
            file,
            path: resolved_path,
            extension,
            file_id,
            identity,
        })
    }

    /// Validates an output file path under one of the allow-listed roots,
    /// refusing path traversal, RAW extensions, and symlinks at any existing
    /// intermediate directory or final file.
    pub fn validate_output(&self, requested: &Path) -> Result<ValidatedOutputPath> {
        let (root, parts) = self.resolve_components(requested)?;
        let mut target = root.to_path_buf();
        for part in &parts {
            target.push(part);
        }
        ensure!(
            !storage::is_raw(&target),
            "export output {:?} cannot overwrite a RAW file",
            target.display()
        );
        // Check every existing prefix component under `root` without following
        // symlinks.
        let mut cur = root.to_path_buf();
        let dir_count = parts.len().saturating_sub(1);
        for part in &parts[..dir_count] {
            cur.push(part);
            match rawmakase_fs::entry(&cur) {
                Ok(entry) => {
                    ensure!(
                        entry.kind != EntryKind::Symlink,
                        "output path {:?} traverses a symlink at {:?}",
                        requested.display(),
                        cur.display()
                    );
                    ensure!(
                        entry.kind == EntryKind::Directory,
                        "output parent {:?} is not a directory",
                        cur.display()
                    );
                }
                Err(rawmakase_fs::FsError::NotFound) => {
                    // Missing intermediate directories will be created safely
                    // when writing.
                    break;
                }
                Err(e) => {
                    return Err(anyhow!(
                        "cannot inspect output parent {:?}: {e}",
                        cur.display()
                    ));
                }
            }
        }
        if let Ok(entry) = rawmakase_fs::entry(&target) {
            ensure!(
                entry.kind != EntryKind::Symlink,
                "output path {:?} is a symlink and is refused",
                target.display()
            );
            ensure!(
                entry.kind == EntryKind::File,
                "output path {:?} exists and is not a regular file",
                target.display()
            );
        }
        Ok(ValidatedOutputPath {
            root: root.to_path_buf(),
            relative_parts: parts,
            path: target,
        })
    }
}

/// A local input file opened safely under an [`AllowedRoots`] entry.
///
/// Holding the open [`File`] pins the underlying file object so execution reads
/// directly from this handle rather than re-opening the path.
#[derive(Debug)]
pub struct OpenedLocalFile {
    /// Open read-only file handle captured before queueing.
    pub file: File,
    /// Verified path below the canonicalized root.
    pub path: PathBuf,
    /// Original file extension (without leading dot), preserved when staging.
    pub extension: String,
    /// OS file object identity (`st_dev`/`st_ino` or Windows file index).
    pub file_id: Option<FileId>,
    /// Content identity (size, mtime, 64 KiB prefix hash) read from `file`.
    pub identity: Identity,
}

impl OpenedLocalFile {
    /// Reads the entire captured file into memory via positional reads (up to
    /// `max_bytes`), verifying the file identity did not change in place.
    pub fn read_all_bounded(&self, max_bytes: u64, cancel: Cancel<'_>) -> Result<Vec<u8>> {
        let meta = self.file.metadata()?;
        ensure!(
            meta.len() <= max_bytes,
            "file {:?} ({} bytes) exceeds limit ({max_bytes} bytes)",
            self.path.display(),
            meta.len()
        );
        let mut out = Vec::with_capacity(meta.len() as usize);
        let mut offset = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            cancel.check("Cancelled")?;
            let n = read_at(&self.file, &mut buf, offset)?;
            if n == 0 {
                break;
            }
            offset = offset.saturating_add(n as u64);
            ensure!(
                offset <= max_bytes,
                "file {:?} grew beyond limit ({max_bytes} bytes)",
                self.path.display()
            );
            out.extend_from_slice(&buf[..n]);
        }
        self.verify_unchanged(offset, &out)?;
        Ok(out)
    }

    /// Streams the captured handle into a private temporary file inside
    /// `staging_dir` carrying the original extension, verifying the file was
    /// not modified in place since capture, and hashing what it copied.
    pub fn stage_into(&self, staging_dir: &Path, cancel: Cancel<'_>) -> Result<Staged> {
        use sha2::Digest;
        std::fs::create_dir_all(staging_dir)?;
        let suffix = if self.extension.is_empty() {
            String::new()
        } else {
            format!(".{}", self.extension)
        };
        let mut tmp = tempfile::Builder::new()
            .prefix("rawmakase-src-")
            .suffix(&suffix)
            .tempfile_in(staging_dir)?;
        let mut offset = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        let mut prefix = Vec::with_capacity(storage::IDENTITY_PREFIX as usize);
        let mut sha = sha2::Sha256::new();
        loop {
            cancel.check("Cancelled")?;
            let n = read_at(&self.file, &mut buf, offset)?;
            if n == 0 {
                break;
            }
            if prefix.len() < storage::IDENTITY_PREFIX as usize {
                let take = (storage::IDENTITY_PREFIX as usize - prefix.len()).min(n);
                prefix.extend_from_slice(&buf[..take]);
            }
            tmp.as_file_mut().write_all(&buf[..n])?;
            sha.update(&buf[..n]);
            offset = offset.saturating_add(n as u64);
        }
        tmp.as_file_mut().flush()?;
        self.verify_unchanged(offset, &prefix)?;
        let identity = Identity::from_file(tmp.as_file_mut())?;
        Ok(Staged {
            // Close the write handle once the copy is flushed so readers (and
            // Windows file operations) never contend with an open write handle.
            file: tmp.into_temp_path(),
            identity,
            sha256: sha.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        })
    }

    fn verify_unchanged(&self, read_len: u64, prefix_bytes: &[u8]) -> Result<()> {
        let meta = self.file.metadata()?;
        let modified_ns = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let take = prefix_bytes.len().min(storage::IDENTITY_PREFIX as usize);
        let hash = storage::fnv1a(storage::FNV_OFFSET, &prefix_bytes[..take]);
        let current = Identity {
            size: read_len,
            modified_ns,
            prefix_hash: format!("{hash:016x}"),
        };
        if current != self.identity {
            return Err(rawmakase_model::error::Changed::new(format!(
                "source file {:?} changed after job capture",
                self.path.display()
            ))
            .into());
        }
        Ok(())
    }
}

/// A private copy of an opened input and the SHA-256 of its bytes.
#[derive(Debug)]
pub struct Staged {
    /// The copy, removed when dropped.
    pub file: tempfile::TempPath,
    /// Content identity of the staged copy on disk (matches `Identity::read(&file)`).
    pub identity: Identity,
    /// Lowercase hex SHA-256 of the copied bytes.
    pub sha256: String,
}

/// A validated local output path strictly below an allowed output root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedOutputPath {
    root: PathBuf,
    relative_parts: Vec<std::ffi::OsString>,
    path: PathBuf,
}

impl ValidatedOutputPath {
    /// Full validated output path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-verifies no symlinks were introduced along the output parent chain
    /// and creates any missing intermediate directories safely before writing.
    pub fn ensure_safe_parent(&self) -> Result<()> {
        let dir_count = self.relative_parts.len().saturating_sub(1);
        let mut cur = self.root.clone();
        for part in &self.relative_parts[..dir_count] {
            cur.push(part);
            match rawmakase_fs::entry(&cur) {
                Ok(entry) => {
                    ensure!(
                        entry.kind != EntryKind::Symlink,
                        "refusing to write through symlink {:?}",
                        cur.display()
                    );
                    ensure!(
                        entry.kind == EntryKind::Directory,
                        "output parent {:?} is not a directory",
                        cur.display()
                    );
                }
                Err(rawmakase_fs::FsError::NotFound) => {
                    rawmakase_fs::create_dir(&cur).map_err(|e| {
                        anyhow!("creating output directory {:?}: {e}", cur.display())
                    })?;
                }
                Err(e) => {
                    return Err(anyhow!(
                        "checking output directory {:?}: {e}",
                        cur.display()
                    ));
                }
            }
        }
        if let Ok(entry) = rawmakase_fs::entry(&self.path) {
            ensure!(
                entry.kind != EntryKind::Symlink,
                "refusing to write to symlink {:?}",
                self.path.display()
            );
            ensure!(
                entry.kind == EntryKind::File,
                "output path {:?} is not a regular file",
                self.path.display()
            );
        }
        Ok(())
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> Result<usize> {
    use std::os::unix::fs::FileExt;
    Ok(file.read_at(buf, offset)?)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> Result<usize> {
    use std::os::windows::fs::FileExt;
    Ok(file.seek_read(buf, offset)?)
}

#[cfg(not(any(unix, windows)))]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut cloned = file.try_clone()?;
    cloned.seek(SeekFrom::Start(offset))?;
    Ok(cloned.read(buf)?)
}

#[cfg(unix)]
fn open_regular_nofollow(root: &Path, parts: &[std::ffi::OsString]) -> Result<File> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::FromRawFd;

    let to_cstring = |bytes: &[u8]| -> Result<CString> {
        CString::new(bytes).map_err(|_| anyhow!("path component contains NUL byte"))
    };

    let root_c = to_cstring(root.as_os_str().as_bytes())?;
    // SAFETY: `root_c` is a NUL-terminated path and flags are valid `open(2)` constants.
    let mut dir_fd = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("opening allow-root {:?}", root.display()));
    }

    let (last, intermediates) = parts
        .split_last()
        .ok_or_else(|| anyhow!("empty relative path"))?;

    for part in intermediates {
        let name_c = match to_cstring(part.as_bytes()) {
            Ok(c) => c,
            Err(e) => {
                // SAFETY: `dir_fd` is an open file descriptor owned by this function.
                unsafe { libc::close(dir_fd) };
                return Err(e);
            }
        };
        // SAFETY: `dir_fd` is an open directory fd, `name_c` is NUL-terminated,
        // and `O_NOFOLLOW | O_DIRECTORY` refuses symlinks and non-directories.
        let next_fd = unsafe {
            libc::openat(
                dir_fd,
                name_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        // SAFETY: `dir_fd` is no longer needed after `openat`.
        unsafe { libc::close(dir_fd) };
        if next_fd < 0 {
            let err = std::io::Error::last_os_error();
            // Linux reports a symlink opened with `O_NOFOLLOW | O_DIRECTORY`
            // as ELOOP, macOS as ENOTDIR (as it does a plain file).
            if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
                bail!("refusing {part:?}: a symlink or not a folder");
            }
            return Err(err).with_context(|| format!("traversing directory {:?}", part));
        }
        dir_fd = next_fd;
    }

    let file_c = match to_cstring(last.as_bytes()) {
        Ok(c) => c,
        Err(e) => {
            // SAFETY: `dir_fd` is an open file descriptor owned by this function.
            unsafe { libc::close(dir_fd) };
            return Err(e);
        }
    };
    // SAFETY: `dir_fd` is an open directory fd, `file_c` is NUL-terminated,
    // and `O_NOFOLLOW` refuses opening a symlink at the final path component.
    let file_fd = unsafe {
        libc::openat(
            dir_fd,
            file_c.as_ptr(),
            // O_NONBLOCK: a FIFO planted under the root must not hang the
            // open; it is refused as not a regular file just below.
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    // SAFETY: `dir_fd` is no longer needed.
    unsafe { libc::close(dir_fd) };
    if file_fd < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ELOOP) {
            bail!("refusing symlink input {:?}", last);
        }
        return Err(err).with_context(|| format!("opening input {:?}", last));
    }
    // SAFETY: `file_fd` is a freshly opened valid file descriptor.
    let file = unsafe { File::from_raw_fd(file_fd) };
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "input {:?} is not a regular file", last);
    // A hard link reaches a file that may live outside the root, as a
    // symlink would; one name per file keeps the root's contents its own.
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.nlink() == 1,
            "refusing input {:?}: it has {} hard links",
            last,
            meta.nlink()
        );
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_regular_nofollow(root: &Path, parts: &[std::ffi::OsString]) -> Result<File> {
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
    }
    let canonical = rawmakase_fs::canonical_below(root, &path).map_err(|e| match e {
        rawmakase_fs::Containment::Outside => {
            anyhow!("path {:?} is outside allow-root", path.display())
        }
        rawmakase_fs::Containment::Symlink(p) => anyhow!("refusing symlink at {:?}", p.display()),
        rawmakase_fs::Containment::MountPoint(p) => {
            anyhow!("refusing mount point at {:?}", p.display())
        }
        rawmakase_fs::Containment::Fs(err) => {
            anyhow!("opening input {:?}: {err}", path.display())
        }
    })?;
    let entry = rawmakase_fs::entry(&canonical)
        .map_err(|e| anyhow!("opening input {:?}: {e}", canonical.display()))?;
    ensure!(
        entry.kind == EntryKind::File,
        "input {:?} is not a regular file",
        canonical.display()
    );
    let file = File::open(&canonical)
        .with_context(|| format!("opening input {:?}", canonical.display()))?;
    if let Ok(opened_id) = rawmakase_fs::handle_id(&file) {
        ensure!(
            opened_id == entry.id,
            "input {:?} changed while opening",
            canonical.display()
        );
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Roots {
        dir: tempfile::TempDir,
        roots: AllowedRoots,
    }

    impl Roots {
        fn root(&self) -> PathBuf {
            self.dir.path().join("root")
        }
        fn outside(&self) -> PathBuf {
            self.dir.path().join("outside")
        }
    }

    /// `root/` (allowed, holding `photo.dng` and `sub/inner.dng`) beside
    /// `outside/secret.dng` (not allowed).
    fn roots() -> Roots {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("photo.dng"), b"photo").unwrap();
        std::fs::write(root.join("sub/inner.dng"), b"inner").unwrap();
        std::fs::write(outside.join("secret.dng"), b"secret").unwrap();
        let roots = AllowedRoots::from_dirs(std::slice::from_ref(&root)).unwrap();
        Roots { dir, roots }
    }

    fn refused(r: &Roots, path: &Path) -> String {
        format!("{:#}", r.roots.open_input(path).unwrap_err())
    }

    #[test]
    fn opens_files_below_the_root_by_relative_or_absolute_path() {
        let r = roots();
        let relative = r.roots.open_input(Path::new("sub/inner.dng")).unwrap();
        assert_eq!(
            relative.read_all_bounded(1024, Cancel::NEVER).unwrap(),
            b"inner"
        );
        let absolute = r.roots.open_input(&r.root().join("photo.dng")).unwrap();
        assert_eq!(absolute.extension, "dng");
        assert_eq!(absolute.identity.size, 5);
    }

    #[test]
    fn refuses_parent_traversal_and_paths_outside_every_root() {
        let r = roots();
        assert!(refused(&r, Path::new("../outside/secret.dng")).contains(".."));
        assert!(refused(&r, Path::new("sub/../photo.dng")).contains(".."));
        assert!(refused(&r, &r.outside().join("secret.dng")).contains("outside"));
        assert!(refused(&r, Path::new("./photo.dng")).contains("'.'"));
        assert!(refused(&r, Path::new("missing.dng")).contains("opening input"));
        // The root itself is a folder, not a file.
        assert!(r.roots.open_input(&r.root()).is_err());
    }

    #[test]
    fn refuses_every_local_path_without_roots() {
        let none = AllowedRoots::empty();
        let err = format!("{:#}", none.open_input(Path::new("photo.dng")).unwrap_err());
        assert!(err.contains("no --allow-root"), "{err}");
        assert!(AllowedRoots::from_dirs(&[PathBuf::from("/no/such/root")]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_to_files_outside_and_inside_the_root() {
        use std::os::unix::fs::symlink;
        let r = roots();
        symlink(r.outside().join("secret.dng"), r.root().join("out.dng")).unwrap();
        symlink(r.root().join("photo.dng"), r.root().join("in.dng")).unwrap();
        assert!(refused(&r, Path::new("out.dng")).contains("symlink"));
        assert!(refused(&r, Path::new("in.dng")).contains("symlink"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlinked_folder_on_the_way() {
        use std::os::unix::fs::symlink;
        let r = roots();
        symlink(r.outside(), r.root().join("linked")).unwrap();
        symlink(r.root().join("sub"), r.root().join("alias")).unwrap();
        assert!(refused(&r, Path::new("linked/secret.dng")).contains("symlink"));
        assert!(refused(&r, Path::new("alias/inner.dng")).contains("symlink"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_hard_link() {
        let r = roots();
        std::fs::hard_link(r.outside().join("secret.dng"), r.root().join("hard.dng")).unwrap();
        assert!(refused(&r, Path::new("hard.dng")).contains("hard links"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_fifo_without_blocking() {
        use std::os::unix::ffi::OsStrExt;
        let r = roots();
        let fifo = r.root().join("pipe.dng");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c` is a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(refused(&r, Path::new("pipe.dng")).contains("not a regular file"));
    }

    #[test]
    fn an_opened_file_changed_in_place_is_stale() {
        let r = roots();
        let opened = r.roots.open_input(Path::new("photo.dng")).unwrap();
        let staging = r.dir.path().join("staging");
        let copy = opened.stage_into(&staging, Cancel::NEVER).unwrap();
        assert_eq!(std::fs::read(&copy.file).unwrap(), b"photo");
        {
            use sha2::Digest;
            let expected: String = sha2::Sha256::digest(b"photo")
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(copy.sha256, expected);
        }
        std::fs::write(r.root().join("photo.dng"), b"changed!").unwrap();
        let err = opened.stage_into(&staging, Cancel::NEVER).unwrap_err();
        assert!(
            err.chain()
                .any(|c| c.is::<rawmakase_model::error::Changed>()),
            "{err:#}"
        );
    }

    #[test]
    fn validates_outputs_below_the_root_only() {
        let r = roots();
        let ok = r
            .roots
            .validate_output(Path::new("new/dir/out.jpg"))
            .unwrap();
        ok.ensure_safe_parent().unwrap();
        assert!(r.root().join("new/dir").is_dir());
        assert!(
            r.roots
                .validate_output(Path::new("../outside/x.jpg"))
                .is_err()
        );
        assert!(r.roots.validate_output(Path::new("photo.dng")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(r.outside(), r.root().join("linked")).unwrap();
            assert!(r.roots.validate_output(Path::new("linked/x.jpg")).is_err());
            std::os::unix::fs::symlink(r.outside().join("secret.dng"), r.root().join("l.jpg"))
                .unwrap();
            assert!(r.roots.validate_output(Path::new("l.jpg")).is_err());
        }
    }
}
