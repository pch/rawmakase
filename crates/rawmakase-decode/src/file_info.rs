//! What a photo's file says of itself without being developed: its info
//! (camera, lens, exposure, size) and when and where it was taken, read from
//! its header, its EXIF or the RAW decoders' read of a container the EXIF
//! reader doesn't know. The catalog session's backfill keeps them in the
//! catalog; export's file naming reads them for a photo it has no record of.
use rawmakase_model::metadata::PhotoInfo;
use std::path::Path;

/// Whether the file can be read now: an offline file, one without
/// permission or a network error is tried again later.
pub fn can_read(path: &Path) -> bool {
    use std::io::Read as _;
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut [0; 1]))
        .is_ok()
}

/// Whether a capture time can be read from this kind of file at all, so
/// files that never yield one are not opened on every launch: JPEG, TIFF,
/// PNG, WebP, AVIF, HEIF and JPEG XL, and every RAW (the EXIF reader's, and the
/// CR3, CRW, MRW and X3F files RAWmakase's own decoders date).
pub fn has_capture_time(path: &Path) -> bool {
    use rawmakase_model::storage::RasterFormat;
    match RasterFormat::of(path) {
        Some(
            RasterFormat::Jpeg
            | RasterFormat::Tiff
            | RasterFormat::Png
            | RasterFormat::Webp
            | RasterFormat::Avif
            | RasterFormat::Heif
            | RasterFormat::Jxl,
        ) => true,
        None => rawmakase_model::storage::is_raw(path),
    }
}

/// When the photo in the file at `path` was taken, in Lightroom's form: from
/// its EXIF, else from the containers whose dates the EXIF reader can't read
/// (the RAW decoders tell CR3, CRW, MRW and X3F files by their first bytes).
pub fn capture_time(path: &Path) -> Option<String> {
    rawmakase_interop::exif::capture_time(path).or_else(|| crate::raw::capture_time(path))
}

/// When the photo in the file at `path` was taken ([`capture_time`]), and
/// where its camera's EXIF GPS says, from one read of its EXIF; a CR3's,
/// MRW's or X3F's GPS from the RAW decoders' read of its EXIF.
pub fn capture_time_and_location(
    path: &Path,
) -> (Option<String>, Option<rawmakase_model::metadata::Location>) {
    match rawmakase_interop::exif::capture_time_and_location(path) {
        Some((time, location)) => (time.or_else(|| crate::raw::capture_time(path)), location),
        None => (
            crate::raw::capture_time(path),
            crate::photo::camera_exif(path).and_then(|e| e.location()),
        ),
    }
}

/// The file's info: `None` when it cannot be read now, `Some(None)` when it
/// has none. Read with `lenses`: a RAW that names its lens only by an id
/// (Pentax's, an older Nikon's) has it named by the imported profile of that
/// id, as opening it does. With `in_pieces`, a RAW's header is read without
/// its sensor data ([`crate::photo::header_metadata`]); without it, or when
/// that can't be read, the file is opened whole.
pub fn read_info(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    in_pieces: bool,
) -> Option<Option<PhotoInfo>> {
    if !can_read(path) {
        return None;
    }
    Some(if crate::photo::source(path).is_raw() {
        // An X3F's, which RAWmakase doesn't decode, from its header alone.
        // One with none may not have been read whole (its preview); its
        // header is read again later, which costs little.
        if let Some(undecoded) = crate::raw::undecoded(path) {
            return (undecoded.info != PhotoInfo::default()).then_some(Some(undecoded.info));
        }
        // From the header alone: the whole RAW is most of the cost and none of
        // the info. When that can't be read, from the file opened whole. A RAW
        // that cannot be opened now (still copying, a network error) is tried
        // again later.
        let header = in_pieces
            .then(|| crate::photo::header_metadata(path, lenses).ok())
            .flatten();
        let metadata = match header {
            Some(metadata) => metadata,
            None => crate::photo::open(path, lenses).ok()?.metadata,
        };
        Some(PhotoInfo::from_metadata(&metadata))
    } else {
        let mut info = rawmakase_interop::exif::photo_info(path).unwrap_or_default();
        // A rendered file's size as shown, after its orientation, from its
        // header alone. A header that cannot be read yet (a file still being copied) is
        // tried again later.
        info.dimensions = Some(crate::raster::dimensions(path)?);
        (info != PhotoInfo::default()).then_some(info)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header that gives no exposure may be one whose EXIF lies beyond the
    /// parts read: that RAW is still read whole.
    #[test]
    fn a_raw_whose_header_has_no_exposure_is_read_whole() {
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let before = crate::raw::whole_file_reads();
        assert!(read_info(&chart, &crate::photo::LensProfiles::none(), true).is_some());
        assert_eq!(crate::raw::whole_file_reads(), before + 1);
    }

    /// A JPEG saved under a RAW's name has a JPEG's info, its size among it.
    /// Read as a RAW, it could never be read, and so was read whole again on
    /// every pass.
    #[test]
    fn a_jpeg_named_as_a_raw_has_a_jpeg_s_info() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("IMG_1.CR2");
        image::RgbImage::new(8, 4).save_with_format(&path, image::ImageFormat::Jpeg)?;
        let before = crate::raw::whole_file_reads();
        let info = read_info(&path, &crate::photo::LensProfiles::none(), true)
            .expect("read now")
            .expect("its info");
        assert_eq!(info.dimensions, Some((8, 4)));
        assert_eq!(crate::raw::whole_file_reads(), before, "read as a RAW");
        Ok(())
    }

    #[test]
    fn capture_times_are_read_from_rendered_files_and_raws() {
        for name in [
            "A.jpg", "A.JPG", "A.jpeg", "A.JPEG", "A.tif", "A.TIF", "A.tiff", "A.png", "A.PNG",
            "A.NEF", "A.dng", "A.ARW", "A.raf", "A.webp", "A.avif", "A.heic", "A.HIF", "A.jxl",
            "A.CR3", "A.crw", "A.X3F", "A.mrw",
        ] {
            assert!(has_capture_time(Path::new(name)), "{name}");
        }
        for name in ["A.gif", "A.xmp", "A", "._A.NEF"] {
            assert!(!has_capture_time(Path::new(name)), "{name}");
        }
    }
}
