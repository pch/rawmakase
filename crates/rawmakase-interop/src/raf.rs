//! Bounded reading of metadata a Fujifilm camera embeds in a RAF file's
//! preview JPEG: its APP1 XMP packet (newer bodies, from X-Pro3 / X-T4 /
//! X100V / GFX100S on) and its MakerNote `Rating` tag (`0x1431`) inside APP1
//! Exif (older bodies, up through X-T3 / X-T30 / X100F / GFX 100).
//!
//! Only the 92-byte RAF header and the preview JPEG's leading marker segments
//! (plus, when needed, the IFD chain to the Fujifilm MakerNote) are read,
//! never the sensor data or full preview scan.
use crate::exif::tag::{EXIF_IFD, MAKER_NOTE};
use crate::jpeg::APP1;
use crate::tiff::{Tiff, kind};
use crate::xml::ns::JPEG_HEADER;
use std::io::{Read, Seek, SeekFrom};

/// RAF file header signature.
const RAF_MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
/// EXIF APP1 payload prefix.
const EXIF_HEADER: &[u8] = b"Exif\0\0";
/// Fujifilm MakerNote header prefix, followed by a little-endian u32 offset to
/// its IFD relative to the start of the MakerNote.
const FUJIFILM_MAKER_NOTE: &[u8] = b"FUJIFILM";
/// ExifTool `FujiFilm:Rating` MakerNote tag (int32u, 0–5).
const FUJIFILM_RATING_TAG: u16 = 0x1431;

/// Maximum JPEG marker segments walked before giving up.
const MAX_SEGMENTS: usize = 1024;
/// Maximum consecutive `0xFF` fill bytes tolerated before a marker code.
const MAX_FILL_BYTES: usize = 64;

const SOS: u8 = 0xda;
const EOI: u8 = 0xd9;

/// Metadata found in a Fujifilm RAF's embedded preview JPEG.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewMeta {
    /// Raw bytes of the APP1 XMP segment (after `http://ns.adobe.com/xap/1.0/\0`),
    /// when present. May end with trailing NUL bytes on some bodies (e.g. X-T5,
    /// X-T4, X100V).
    pub xmp: Option<Vec<u8>>,
    /// File offset and byte length of the APP1 Exif TIFF inside the preview
    /// JPEG, recorded so [`Self::makernote_rating`] can read it lazily without
    /// re-walking JPEG segments.
    exif_tiff: Option<(u64, u64)>,
}

impl PreviewMeta {
    /// Reads Fujifilm MakerNote tag `0x1431` (`Rating`, 0–5) from the preview
    /// JPEG's APP1 Exif, if present and valid. Real I/O errors (other than
    /// `UnexpectedEof`) are returned as `Err`.
    pub fn makernote_rating<R: Read + Seek>(&self, r: &mut R) -> std::io::Result<Option<i32>> {
        let Some((at, len)) = self.exif_tiff else {
            return Ok(None);
        };
        makernote_rating_in(r, at, len)
    }
}

/// Reads `buf` completely from `r`; returns `Ok(false)` on `UnexpectedEof`
/// (truncated/malformed container) while propagating real I/O errors.
fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<bool> {
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Reads the embedded preview JPEG's APP1 XMP packet and locates its APP1 Exif
/// TIFF from the Fujifilm RAF in `r`.
///
/// Returns `Ok(None)` if `r` is not a valid RAF header or its preview JPEG
/// pointer is out of bounds or does not start with a JPEG SOI marker
/// (`0xFF 0xD8`). Real I/O errors (other than `UnexpectedEof`) are returned as
/// `Err`.
pub fn preview_meta<R: Read + Seek>(r: &mut R) -> std::io::Result<Option<PreviewMeta>> {
    let Some((jpeg_offset, jpeg_len)) = preview_jpeg(r)? else {
        return Ok(None);
    };
    let Some(jpeg_end) = jpeg_offset.checked_add(jpeg_len) else {
        return Ok(None);
    };

    r.seek(SeekFrom::Start(jpeg_offset))?;
    let mut soi = [0u8; 2];
    if !read_exact_or_eof(r, &mut soi)? || soi != [0xff, 0xd8] {
        return Ok(None);
    }

    let mut meta = PreviewMeta::default();
    let mut at = jpeg_offset + 2;

    for _ in 0..MAX_SEGMENTS {
        if at.checked_add(2).is_none_or(|n| n > jpeg_end) {
            break;
        }
        r.seek(SeekFrom::Start(at))?;
        let mut byte = [0u8; 1];
        if !read_exact_or_eof(r, &mut byte)? || byte[0] != 0xff {
            break;
        }
        at += 1;

        // Skip any extra 0xFF fill bytes before the marker code.
        let mut fill = 0usize;
        while byte[0] == 0xff {
            if at >= jpeg_end || fill >= MAX_FILL_BYTES {
                return Ok(Some(meta));
            }
            if !read_exact_or_eof(r, &mut byte)? {
                return Ok(Some(meta));
            }
            at += 1;
            fill += 1;
        }
        let marker = byte[0];
        if marker == 0x00 || marker == SOS || marker == EOI {
            break;
        }
        // Standalone markers with no length field (TEM, RST0..RST7).
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }

        if at.checked_add(2).is_none_or(|n| n > jpeg_end) {
            break;
        }
        let mut len_bytes = [0u8; 2];
        if !read_exact_or_eof(r, &mut len_bytes)? {
            break;
        }
        at += 2;
        let seg_len = u16::from_be_bytes(len_bytes);
        if seg_len < 2 {
            break;
        }
        let payload_len = u64::from(seg_len - 2);
        let payload_at = at;
        let Some(next) = payload_at
            .checked_add(payload_len)
            .filter(|&n| n <= jpeg_end)
        else {
            break;
        };

        if marker == APP1 && (meta.xmp.is_none() || meta.exif_tiff.is_none()) {
            let prefix_len = (payload_len as usize).min(JPEG_HEADER.len());
            let mut prefix = [0u8; 29];
            debug_assert_eq!(prefix.len(), JPEG_HEADER.len());
            if !read_exact_or_eof(r, &mut prefix[..prefix_len])? {
                break;
            }
            if meta.xmp.is_none()
                && payload_len > JPEG_HEADER.len() as u64
                && &prefix[..JPEG_HEADER.len()] == JPEG_HEADER
            {
                let xmp_len = (payload_len as usize) - JPEG_HEADER.len();
                let mut packet = vec![0u8; xmp_len];
                if !read_exact_or_eof(r, &mut packet)? {
                    break;
                }
                meta.xmp = Some(packet);
            } else if meta.exif_tiff.is_none()
                && prefix_len >= EXIF_HEADER.len()
                && &prefix[..EXIF_HEADER.len()] == EXIF_HEADER
            {
                meta.exif_tiff = Some((
                    payload_at + EXIF_HEADER.len() as u64,
                    payload_len - EXIF_HEADER.len() as u64,
                ));
            }
            if meta.xmp.is_some() && meta.exif_tiff.is_some() {
                break;
            }
        }
        at = next;
    }

    Ok(Some(meta))
}

/// Locates the embedded preview JPEG `(offset, length)` in a Fujifilm RAF
/// header (big-endian u32 pointers at bytes `84..92`), verifying both the RAF
/// magic and that the preview lies within `r`'s length.
fn preview_jpeg<R: Read + Seek>(r: &mut R) -> std::io::Result<Option<(u64, u64)>> {
    r.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 92];
    if !read_exact_or_eof(r, &mut head)? || !head.starts_with(RAF_MAGIC) {
        return Ok(None);
    }
    let file_len = r.seek(SeekFrom::End(0))?;
    let offset = u64::from(u32::from_be_bytes([head[84], head[85], head[86], head[87]]));
    let len = u64::from(u32::from_be_bytes([head[88], head[89], head[90], head[91]]));
    if len < 2 || offset.checked_add(len).is_none_or(|end| end > file_len) {
        return Ok(None);
    }
    Ok(Some((offset, len)))
}

/// Wraps a `Read + Seek` reader so real I/O errors surfaced inside
/// `Option`-returning `Tiff` reads are captured and propagated instead of being
/// mistaken for absent tags.
struct ErrorCapture<'a, R> {
    inner: &'a mut R,
    error: Option<std::io::Error>,
}

impl<R: Read> Read for ErrorCapture<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.inner.read(buf) {
            Ok(n) => Ok(n),
            Err(e) => {
                if self.error.is_none()
                    && !matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::UnexpectedEof
                    )
                {
                    self.error = Some(std::io::Error::new(e.kind(), e.to_string()));
                }
                Err(e)
            }
        }
    }
}

impl<R: Seek> Seek for ErrorCapture<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match self.inner.seek(pos) {
            Ok(p) => Ok(p),
            Err(e) => {
                if self.error.is_none() && e.kind() != std::io::ErrorKind::Interrupted {
                    self.error = Some(std::io::Error::new(e.kind(), e.to_string()));
                }
                Err(e)
            }
        }
    }
}

/// Reads Fujifilm MakerNote tag `0x1431` (`Rating`, 0–5) from the TIFF of
/// `len` bytes starting at `at` in `r`.
fn makernote_rating_in<R: Read + Seek>(
    r: &mut R,
    at: u64,
    len: u64,
) -> std::io::Result<Option<i32>> {
    let mut wrapped = ErrorCapture {
        inner: r,
        error: None,
    };
    let rating = makernote_rating_in_tiff(&mut wrapped, at, len);
    if let Some(err) = wrapped.error {
        return Err(err);
    }
    Ok(rating)
}

fn makernote_rating_in_tiff<R: Read + Seek>(r: &mut R, at: u64, len: u64) -> Option<i32> {
    let mut t = Tiff::open_within(r, at, len)?;
    let main = t.ifd(t.first)?;
    let exif_at = t.offset(main.get(&EXIF_IFD)?)?;
    let exif = t.ifd(exif_at)?;
    let mn = exif.get(&MAKER_NOTE)?;
    let mn_len = u64::from(mn.count).checked_mul(mn.type_size()? as u64)?;
    if mn_len < 12 {
        return None;
    }
    let mn_at = u64::from(t.u32(&mn.value));
    // Fujifilm's MakerNote IFD is always little-endian with offsets relative
    // to the start of the "FUJIFILM" header, even when the enclosing EXIF TIFF
    // is big-endian. Bound reads by the declared MakerNote length, clamped to
    // the enclosing APP1 Exif segment (`len`).
    let bound = mn_len.min(len.checked_sub(mn_at)?);
    let mut note = t.part(mn_at, Some(bound), true)?;
    let head = note.bytes(0, 12)?;
    if !head.starts_with(FUJIFILM_MAKER_NOTE) {
        return None;
    }
    let dir_at = u64::from(u32::from_le_bytes(head[8..12].try_into().ok()?));
    let dir = note.ifd(dir_at)?;
    let entry = dir.get(&FUJIFILM_RATING_TAG)?;
    if entry.count != 1 {
        return None;
    }
    let value = match entry.kind {
        kind::LONG => note.u32(&entry.value),
        kind::SHORT => u32::from(note.u16(&entry.value)),
        _ => return None,
    };
    (value <= 5).then_some(value as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct CountingReader<R> {
        inner: R,
        bytes_read: usize,
    }
    impl<R: Read> Read for CountingReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.bytes_read += n;
            Ok(n)
        }
    }
    impl<R: Seek> Seek for CountingReader<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + payload.len());
        out.extend([0xff, marker]);
        out.extend(((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn wrap_raf(jpeg: &[u8], extra_tail: usize) -> Vec<u8> {
        let mut out = b"FUJIFILMCCD-RAW 0201FF000000X-T5".to_vec();
        out.resize(148, 0);
        out[84..88].copy_from_slice(&148u32.to_be_bytes());
        out[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        out.extend_from_slice(jpeg);
        out.resize(out.len() + extra_tail, 0xaa);
        out
    }

    fn fuji_exif(big_endian_tiff: bool, rating_entry: Option<(u16, u32, u32)>) -> Vec<u8> {
        let mut mn = b"FUJIFILM".to_vec();
        mn.extend(12u32.to_le_bytes());
        if let Some((kind_code, count, val)) = rating_entry {
            mn.extend(1u16.to_le_bytes());
            mn.extend(FUJIFILM_RATING_TAG.to_le_bytes());
            mn.extend(kind_code.to_le_bytes());
            mn.extend(count.to_le_bytes());
            mn.extend(val.to_le_bytes());
        } else {
            mn.extend(1u16.to_le_bytes());
            mn.extend(0x1401u16.to_le_bytes());
            mn.extend(kind::SHORT.to_le_bytes());
            mn.extend(1u32.to_le_bytes());
            mn.extend([0; 4]);
        }
        mn.extend(0u32.to_le_bytes());

        let u16b = |v: u16| {
            if big_endian_tiff {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let u32b = |v: u32| {
            if big_endian_tiff {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };

        let mut tiff = if big_endian_tiff {
            b"MM\0*".to_vec()
        } else {
            b"II*\0".to_vec()
        };
        tiff.extend(u32b(8));
        // IFD0 at 8
        tiff.extend(u16b(1));
        tiff.extend(u16b(EXIF_IFD));
        tiff.extend(u16b(kind::LONG));
        tiff.extend(u32b(1));
        tiff.extend(u32b(26));
        tiff.extend(u32b(0));
        // ExifIFD at 26
        tiff.extend(u16b(1));
        tiff.extend(u16b(MAKER_NOTE));
        tiff.extend(u16b(kind::UNDEFINED));
        tiff.extend(u32b(mn.len() as u32));
        tiff.extend(u32b(44));
        tiff.extend(u32b(0));
        assert_eq!(tiff.len(), 44);
        tiff.extend_from_slice(&mn);
        tiff
    }

    #[test]
    fn reads_xmp_past_64kib_exif_without_reading_sensor_data() {
        // Real X-T5 / GFX100RF RAFs put a 65,448-byte APP1 Exif before the
        // APP1 XMP at RAF offset 65,600. Verify we skip over EXIF and never
        // touch the trailing preview/sensor bytes.
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend(fuji_exif(true, None));
        exif_payload.resize(65_446, 0); // segment length field = 65,448

        let packet = b"<x:xmpmeta><xmp:Rating>3</xmp:Rating></x:xmpmeta>\0\0".to_vec();
        let mut xmp_payload = JPEG_HEADER.to_vec();
        xmp_payload.extend_from_slice(&packet);

        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend(segment(APP1, &xmp_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02]);
        jpeg.resize(jpeg.len() + 200_000, 0x55);
        jpeg.extend([0xff, EOI]);

        let raf = wrap_raf(&jpeg, 1_000_000);
        let mut reader = CountingReader {
            inner: Cursor::new(&raf),
            bytes_read: 0,
        };
        let meta = preview_meta(&mut reader).unwrap().unwrap();
        assert_eq!(meta.xmp, Some(packet));
        // Only RAF header (92) + SOI (2) + 2 segment headers/prefixes + packet.
        assert!(
            reader.bytes_read < 1024,
            "read too much: {}",
            reader.bytes_read
        );
    }

    #[test]
    fn reads_makernote_rating_and_ignores_dummy_app1() {
        // Simulates X-Pro2 / X-T2: big-endian EXIF TIFF with little-endian
        // Fujifilm MakerNote tag 0x1431 plus a second 10-NUL APP1 segment and
        // an empty APP1 XMP header (payload_len == 29).
        for (big_endian, kind_code, raw_val, want) in [
            (true, kind::LONG, 3, Some(3)),
            (false, kind::LONG, 0, Some(0)),
            (true, kind::SHORT, 5, Some(5)),
            (true, kind::LONG, 6, None),
            (true, kind::LONG, u32::MAX, None),
        ] {
            let mut exif_payload = b"Exif\0\0".to_vec();
            exif_payload.extend(fuji_exif(big_endian, Some((kind_code, 1, raw_val))));
            let mut jpeg = vec![0xff, 0xd8];
            jpeg.extend(segment(APP1, &exif_payload));
            jpeg.extend(segment(APP1, &[0u8; 10])); // X-Pro2 / X-T2 dummy APP1
            jpeg.extend(segment(APP1, JPEG_HEADER)); // Empty XMP header (payload_len == 29)
            jpeg.extend([0xff, 0xff, 0xd0]); // fill byte + RST0
            jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
            let raf = wrap_raf(&jpeg, 1024);
            let mut cursor = Cursor::new(&raf);
            let meta = preview_meta(&mut cursor).unwrap().unwrap();
            assert_eq!(meta.xmp, None);
            assert_eq!(meta.makernote_rating(&mut cursor).unwrap(), want);
        }

        // Count != 1 is rejected.
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend(fuji_exif(true, Some((kind::LONG, 2, 3))));
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
        let raf = wrap_raf(&jpeg, 0);
        let mut cursor = Cursor::new(&raf);
        let meta = preview_meta(&mut cursor).unwrap().unwrap();
        assert_eq!(meta.makernote_rating(&mut cursor).unwrap(), None);

        // A MakerNote IFD offset pointing past the declared MakerNote length
        // into later EXIF bytes must not be read.
        let mut exif_payload = b"Exif\0\0".to_vec();
        let mut tiff = fuji_exif(true, None);
        // Append a valid-looking MakerNote IFD with Rating=4 right after the
        // declared MakerNote bytes, and point the MakerNote header's dir_at to
        // that trailing offset.
        let mn_start = 44usize;
        let mn_len = tiff.len() - mn_start;
        tiff[mn_start + 8..mn_start + 12].copy_from_slice(&(mn_len as u32).to_le_bytes());
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(FUJIFILM_RATING_TAG.to_le_bytes());
        tiff.extend(kind::LONG.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(4u32.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        exif_payload.extend(tiff);
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
        let raf = wrap_raf(&jpeg, 0);
        let mut cursor = Cursor::new(&raf);
        let meta = preview_meta(&mut cursor).unwrap().unwrap();
        assert_eq!(meta.makernote_rating(&mut cursor).unwrap(), None);
    }

    #[test]
    fn io_errors_past_exif_and_in_makernote_are_propagated() {
        struct FailingReader {
            inner: Cursor<Vec<u8>>,
            fail_from: u64,
        }
        impl Read for FailingReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.inner.position() >= self.fail_from {
                    return Err(std::io::Error::other("simulated disk read error"));
                }
                self.inner.read(buf)
            }
        }
        impl Seek for FailingReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }

        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend(fuji_exif(true, None));
        exif_payload.resize(65_446, 0);
        let mut xmp_payload = JPEG_HEADER.to_vec();
        xmp_payload.extend_from_slice(b"<x:xmpmeta><xmp:Rating>3</xmp:Rating></x:xmpmeta>");
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend(segment(APP1, &xmp_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
        let raf = wrap_raf(&jpeg, 0);

        let mut failing = FailingReader {
            inner: Cursor::new(raf),
            fail_from: 65_600,
        };
        let err = preview_meta(&mut failing).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);

        // I/O error inside APP1 Exif MakerNote (after preview_meta succeeds).
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend(fuji_exif(true, Some((kind::LONG, 1, 3))));
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
        let raf = wrap_raf(&jpeg, 0);
        let mut cursor = Cursor::new(raf.clone());
        let meta = preview_meta(&mut cursor).unwrap().unwrap();
        assert_eq!(meta.xmp, None);
        let mut failing_mn = FailingReader {
            inner: Cursor::new(raf),
            fail_from: 148 + 2 + 4 + 6 + 44, // start of MakerNote inside EXIF TIFF
        };
        let err = meta.makernote_rating(&mut failing_mn).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
    }

    #[test]
    fn non_raf_truncated_and_corrupt_inputs_never_panic() {
        assert_eq!(preview_meta(&mut Cursor::new(b"not a raf")).unwrap(), None);
        assert_eq!(
            preview_meta(&mut Cursor::new(&[0xff, 0xd8, 0xff, 0xd9])).unwrap(),
            None
        );

        // Excessive 0xFF fill bytes stop cleanly.
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(std::iter::repeat_n(0xffu8, 256));
        let raf = wrap_raf(&jpeg, 0);
        let meta = preview_meta(&mut Cursor::new(&raf)).unwrap().unwrap();
        assert_eq!(meta.xmp, None);

        // Invalid segment length (< 2) stops cleanly.
        let bad_len = wrap_raf(&[0xff, 0xd8, 0xff, APP1, 0x00, 0x01], 0);
        let meta = preview_meta(&mut Cursor::new(&bad_len)).unwrap().unwrap();
        assert_eq!(meta.xmp, None);

        // Truncated and single-byte mutated RAFs never panic.
        let mut exif_payload = b"Exif\0\0".to_vec();
        exif_payload.extend(fuji_exif(true, Some((kind::LONG, 1, 4))));
        let mut xmp_payload = JPEG_HEADER.to_vec();
        xmp_payload.extend_from_slice(b"<x:xmpmeta/>");
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(segment(APP1, &exif_payload));
        jpeg.extend(segment(APP1, &xmp_payload));
        jpeg.extend([0xff, SOS, 0x00, 0x02, 0xff, EOI]);
        let raf = wrap_raf(&jpeg, 0);

        // Confirm unmutated baseline exercises both XMP and MakerNote decoding.
        let mut base = Cursor::new(&raf);
        let base_meta = preview_meta(&mut base).unwrap().unwrap();
        assert_eq!(base_meta.xmp.as_deref(), Some(b"<x:xmpmeta/>".as_slice()));
        assert_eq!(base_meta.makernote_rating(&mut base).unwrap(), Some(4));

        for n in 0..raf.len() {
            let mut c = Cursor::new(&raf[..n]);
            if let Ok(Some(meta)) = preview_meta(&mut c) {
                let _ = meta.makernote_rating(&mut c);
            }
        }
        for i in 0..raf.len() {
            let mut mutated = raf.clone();
            mutated[i] ^= 0x5a;
            let mut c = Cursor::new(&mutated);
            if let Ok(Some(meta)) = preview_meta(&mut c) {
                let _ = meta.makernote_rating(&mut c);
            }
        }
    }
}
