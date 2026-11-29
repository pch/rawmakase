//! Publishing a merge: its DNG staged in the destination folder, synced, the
//! sources checked unchanged, then renamed into place without replacing any
//! file. Nothing is published after a cancel or a failure; the staged file is
//! removed.
use crate::{Encoded, Error, Extras, FrameInput, Merged, name};
use rawmakase_cancel::Cancel;
use rawmakase_model::storage::{self, Identity};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where [`write_dng`] puts the merged DNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// In `folder`, named `<stem>.dng` or `<stem>-2.dng`, `-3`… when taken.
    Beside { folder: PathBuf, stem: String },
    /// Exactly this path, which must not exist.
    Exactly(PathBuf),
}

/// The most names [`Destination::Beside`] tries.
const MOST_NAMES: u32 = 1000;

/// Writes `merged`'s DNG, with `extras`, to `destination` and returns its
/// path. Fails with
/// [`Error::SourceChanged`] when a source no longer has the identity the merge
/// captured, and [`Error::Cancelled`] when `cancel` is set before it is in
/// place; either way nothing is published.
pub fn write_dng(
    merged: &Merged,
    extras: &Extras<'_>,
    destination: &Destination,
    cancel: Cancel<'_>,
) -> Result<PathBuf, Error> {
    write_encoded(&merged.dng, &merged.inputs, extras, destination, cancel)
}

/// Stages a linear DNG, verifies its sources and publishes without overwriting
/// another file. This is the same publication path used by [`write_dng`].
pub fn write_encoded(
    encoded: &Encoded,
    inputs: &[FrameInput],
    extras: &Extras<'_>,
    destination: &Destination,
    cancel: Cancel<'_>,
) -> Result<PathBuf, Error> {
    let dng = encoded.with(extras)?;
    let folder = destination.folder();
    let failed = |e: &dyn std::fmt::Display| Error::Write {
        folder: folder.to_path_buf(),
        why: e.to_string(),
    };
    let mut staged = storage::staging_file(folder).map_err(|e| failed(&e))?;
    let mut out = std::io::BufWriter::new(staged.as_file_mut());
    dng.write_to(&mut out)
        .and_then(|()| out.flush())
        .map_err(|e| failed(&e))?;
    drop(out);
    staged.as_file().sync_all().map_err(|e| failed(&e))?;
    for input in inputs {
        if Identity::read(&input.path).ok().as_ref() != Some(&input.identity) {
            return Err(Error::SourceChanged(name(&input.path)));
        }
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut last = None;
    for path in destination.paths() {
        match storage::persist_noclobber(staged, &path) {
            Ok(_) => {
                // The file is in place under its name: a folder that can't be
                // synced leaves only its durability across a crash in doubt,
                // which is no reason to report the merge as not saved.
                let _ = storage::sync_dir(folder);
                return Ok(path);
            }
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                staged = e.file;
                last = Some(path);
            }
            // Dropping the staged file removes it.
            Err(e) => return Err(failed(&e.error)),
        }
    }
    Err(Error::Exists(last.unwrap_or_else(|| folder.to_path_buf())))
}

/// The `n`th name (from 1) of a merge of `stem`.
fn numbered(stem: &str, n: u32) -> String {
    match n {
        1 => format!("{stem}.dng"),
        n => format!("{stem}-{n}.dng"),
    }
}

impl Destination {
    /// The paths [`write_dng`] tries, in order, the first free one taken.
    pub fn paths(&self) -> Box<dyn Iterator<Item = PathBuf> + '_> {
        match self {
            Self::Beside { folder, stem } => {
                Box::new((1..=MOST_NAMES).map(move |n| folder.join(numbered(stem, n))))
            }
            Self::Exactly(path) => Box::new(std::iter::once(path.clone())),
        }
    }
    /// The folder the DNG goes in.
    pub fn folder(&self) -> &Path {
        match self {
            Self::Beside { folder, .. } => folder,
            Self::Exactly(path) => storage::parent_dir(path),
        }
    }
    /// Beside the photo at `path` (the active photo of the bracket), named
    /// after it.
    pub fn beside(path: &Path) -> Self {
        Self::beside_with_suffix(path, "HDR")
    }

    /// Beside the panorama's first source, with a `-Pano` suffix.
    pub fn panorama_beside(path: &Path) -> Self {
        Self::beside_with_suffix(path, "Pano")
    }

    fn beside_with_suffix(path: &Path, suffix: &str) -> Self {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        Self::Beside {
            folder: storage::parent_dir(path).to_path_buf(),
            stem: format!("{stem}-{suffix}"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_follow_lightroom() {
        let source = std::path::Path::new("IMG_9814.NEF");
        let names = |destination: super::Destination| {
            destination
                .paths()
                .take(2)
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(super::Destination::beside(source)),
            ["IMG_9814-HDR.dng", "IMG_9814-HDR-2.dng"]
        );
        assert_eq!(
            names(super::Destination::panorama_beside(source)),
            ["IMG_9814-Pano.dng", "IMG_9814-Pano-2.dng"]
        );
    }
}
