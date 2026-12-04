//! Window-free refusal and source types shared by the Library, Develop loader
//! and worker pipeline.
use super::previews::source::EditSource;
use crate::catalog::Photo;

/// Why Develop cannot open a photo: offline, unusable editable preview, or an
/// unsupported raster format.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Refusal {
    /// Offline, without an editable preview.
    Offline,
    /// Offline, with an editable preview that can't stand in for it.
    Copy(Unusable),
    /// A JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL of a kind Develop can't edit: its `format` (e.g. "JPG")
    /// and the `reason` (e.g. "CMYK").
    Unsupported { format: String, reason: String },
}
impl Refusal {
    /// What opening `path` failed with, when it is a refusal rather than an error:
    /// a JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL of a kind Develop can't edit.
    pub(in crate::app) fn opening(path: &std::path::Path, error: &anyhow::Error) -> Option<Self> {
        error
            .downcast_ref::<crate::raster::Unsupported>()
            .map(|unsupported| Self::unsupported(path, unsupported))
    }
    fn unsupported(path: &std::path::Path, unsupported: &crate::raster::Unsupported) -> Self {
        Self::Unsupported {
            format: path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_uppercase())
                .unwrap_or_default(),
            reason: unsupported.0.clone(),
        }
    }
    /// A word or two, shown beside a greyed-out Open in Develop.
    pub(in crate::app) fn label(&self) -> String {
        match self {
            Self::Offline | Self::Copy(_) => "Offline".into(),
            Self::Unsupported { format, .. } => format!("{format} file"),
        }
    }
    /// The reason in full, with what to do about it.
    pub(in crate::app) fn detail(&self) -> String {
        match self {
            Self::Offline => {
                "The photo is offline. Right-click it and choose Find on Disk… to pick its file, or relink its folder with Locate root folder or Locate this folder."
                    .into()
            }
            Self::Copy(Unusable::OutOfDate) => {
                "The photo is offline, and its editable preview is out of date. Build it again while the original is online, or right-click the photo and choose Find on Disk… to pick its file."
                    .into()
            }
            Self::Copy(Unusable::NotAbsent) => {
                "The photo's file is there but can't be read, so its editable preview can't stand in for it. Check that its drive or folder can be read."
                    .into()
            }
            Self::Copy(Unusable::Unreadable(why)) => format!(
                "The photo is offline, and its editable preview can't be read from the catalog: {why}"
            ),
            Self::Unsupported { reason, .. } => format!("RAWmakase can't edit {reason} images"),
        }
    }
}

/// The file a render of a photo in Develop was decoded from, as read before it
/// was decoded: the photo's original, or its editable preview's file.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) enum RenderedFrom<'a> {
    Original(&'a crate::storage::Identity),
    Copy(&'a std::path::Path, &'a crate::storage::Identity),
}

/// Why an offline photo's editable preview can't stand in for its original.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Unusable {
    /// The catalog marks it out of date (the original came back as another
    /// file), or its file is missing: it is built again while the original is
    /// online.
    OutOfDate,
    /// Something is at the original's path that can't be read (a folder
    /// without permission, a share that stopped answering): a copy stands in
    /// only for a file that is certainly not there.
    NotAbsent,
    /// The catalog's record of it can't be read.
    Unreadable(String),
}

/// A catalog photo as Develop would open it.
#[derive(Clone)]
pub(in crate::app) struct DevelopSource {
    pub path: std::path::PathBuf,
    pub edit: EditSource,
    /// Identifies `edit` (the defaults included), the file and the demosaic: it
    /// changes whenever any of them does.
    pub tag: String,
}

/// Why Develop cannot open a photo whose file is `available` or not, by what is
/// known without reading the file.
pub(in crate::app) fn availability_refusal(available: bool) -> Option<Refusal> {
    (!available).then_some(Refusal::Offline)
}

/// Why Develop cannot open `photo`, if it cannot, given whether its file is
/// `available`.
pub(in crate::app) fn develop_refusal(photo: &Photo, available: bool) -> Option<Refusal> {
    if let Some(refusal) = availability_refusal(available) {
        return Some(refusal);
    }
    if crate::storage::is_raw(&photo.path) {
        return None;
    }
    crate::raster::probe(&photo.path)
        .err()
        .map(|unsupported| Refusal::unsupported(&photo.path, &unsupported))
}
