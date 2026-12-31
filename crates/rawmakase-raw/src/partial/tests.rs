use super::{
    HEAD, MAX_PART, Sparse, TAIL, checked, header_from_file, in_pieces, largest_in_pieces,
    largest_preview_from_file, placeholder_previews_from_file, preview_from_file,
};
use crate::container::cr2::tests::{Entry, put_ifd, shorts};
use crate::container::nef::tests::nef;
use crate::container::raf::tests::{block, entries, raf_with_jpeg, records};
use crate::container::test_tiff::{E, dir, long, short, tiff};
use crate::io::Order;
use std::io::Cursor;

const LE: Order = Order::Little;

/// A JPEG of `w` × `h` pixels as far as its frame header says, `body` bytes
/// long between that and its end.
fn jpeg(w: u16, h: u16, body: usize) -> Vec<u8> {
    let mut j = vec![0xff, 0xd8, 0xff, 0xc0, 0, 17, 8];
    j.extend(h.to_be_bytes());
    j.extend(w.to_be_bytes());
    j.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    j.extend((0..body).map(|i| (i % 251) as u8));
    j.extend([0xff, 0xd9]);
    j
}

/// A small NEF the readers open (a Nikon small RAW), its sensor data followed
/// by `gap` bytes standing in for a camera's, then JPEG previews of `sizes`,
/// then a directory for each, linked from IFD0: at the file's end, or before
/// `after` more bytes of filler.
fn nef_with_previews(gap: usize, sizes: &[([u16; 2], usize)], after: usize) -> Vec<u8> {
    let jpegs = sizes
        .iter()
        .map(|&([w, h], body)| jpeg(w, h, body))
        .collect();
    nef_with_jpegs(gap, jpegs, after)
}

/// [`nef_with_previews`] with these JPEGs as its previews.
fn nef_with_jpegs(gap: usize, jpegs: Vec<Vec<u8>>, after: usize) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..8 {
        let x = 1000u64 | 1000 << 12 | 2048 << 24 | 2048 << 36;
        data.extend(&x.to_le_bytes()[..6]);
    }
    let mut f = nef("NIKON D810", 4, 4, 12, 34713, &[], &data);
    f.resize(f.len() + gap + f.len() % 2, 0x55);
    let mut previews = Vec::new();
    for j in jpegs {
        previews.push((f.len() as u32, j.len() as u32));
        f.extend(j);
        f.resize(f.len() + f.len() % 2, 0);
    }
    let mut links = Vec::new();
    for (at, len) in previews {
        let here = f.len() as u32;
        let d = dir(&[long(LE, 513, &[at]), long(LE, 514, &[len])], here, LE);
        links.push(here);
        f.extend(d);
    }
    // IFD0 links to the first, each to the next.
    let ifd0 = u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(f[ifd0..ifd0 + 2].try_into().unwrap()) as usize;
    let mut link_at = ifd0 + 2 + 12 * count;
    for here in links {
        f[link_at..link_at + 4].copy_from_slice(&here.to_le_bytes());
        link_at = here as usize + 2 + 12 * 2;
    }
    f.resize(f.len() + after, 0x55);
    f
}

/// [`jpeg`] with an APP1 segment of `app` bytes before its frame header, as
/// a camera's EXIF with its own thumbnail can be.
fn jpeg_after_app(w: u16, h: u16, app: u16, body: usize) -> Vec<u8> {
    let plain = jpeg(w, h, body);
    let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
    j.extend(app.to_be_bytes());
    j.extend((2..app).map(|i| (i % 7) as u8));
    j.extend(&plain[2..]);
    j
}

fn sizes() -> Vec<([u16; 2], usize)> {
    // A Nikon's: a small JPEG, one of 640 pixels and a full-size one.
    vec![
        ([160, 120], 3_000),
        ([640, 424], 40_000),
        ([4928, 3264], 900_000),
    ]
}

#[test]
fn previews_past_the_head_are_read_without_the_rest() {
    let file = nef_with_previews(3 << 20, &sizes(), 0);
    let info = crate::open(&file).unwrap();
    for edge in [640, 4000] {
        let whole = crate::preview_reaching(&info, &file, edge).unwrap();
        let partial = preview_from_file(&mut Cursor::new(&file), edge).unwrap();
        assert_eq!(partial.preview, whole.as_ref(), "edge {edge}");
        assert_eq!(partial.info.flip, info.flip);
        assert_eq!(partial.info.variant, info.variant);
        // The head, the tail, each candidate's start and the preview.
        assert!(
            partial.read < HEAD + TAIL + 3 * (64 << 10) + whole.len() as u64,
            "read {} of {}",
            partial.read,
            file.len()
        );
    }
    // The 640-pixel preview is chosen for a 640-pixel thumbnail, not the full-size one.
    let small = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert!(small.preview.len() < 100_000);
    assert!(small.read < file.len() as u64 / 4);
}

#[test]
fn directories_beyond_the_start_and_the_end_are_followed() {
    // The previews' directories are neither near the start nor at the end,
    // as an older PEF's or a Nikon 1's: each is read where the link before
    // it says, not taken for a file with fewer previews.
    let file = nef_with_previews(3 << 20, &sizes(), 1 << 20);
    let info = crate::open(&file).unwrap();
    for edge in [640, 4000] {
        let whole = crate::preview_reaching(&info, &file, edge).unwrap();
        let partial = preview_from_file(&mut Cursor::new(&file), edge).unwrap();
        assert_eq!(partial.preview, whole.as_ref(), "edge {edge}");
        assert!(partial.read < HEAD + TAIL + 4 * (64 << 10) + whole.len() as u64);
    }
    let header = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&header.info), facts(&info));
}

#[test]
fn a_directory_cut_by_the_end_of_the_start_is_read_whole() {
    // The first preview's directory starts ten bytes before the end of the
    // part read first: its count reads, its entries would read as zeros.
    let first_link = |file: &[u8]| {
        let ifd0 = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(file[ifd0..ifd0 + 2].try_into().unwrap()) as usize;
        let link = ifd0 + 2 + 12 * count;
        u32::from_le_bytes(file[link..link + 4].try_into().unwrap()) as usize
    };
    let small = [([160, 120], 3_000), ([640, 424], 40_000)];
    let unmoved = first_link(&nef_with_previews(0, &small, 1 << 20));
    let file = nef_with_previews(HEAD as usize - 10 - unmoved, &small, 1 << 20);
    assert_eq!(first_link(&file), HEAD as usize - 10);
    let info = crate::open(&file).unwrap();
    assert_eq!(info.previews.len(), 2);
    let whole = crate::preview_reaching(&info, &file, 640).unwrap();
    let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert_eq!(partial.preview, whole.as_ref());
    assert_eq!(partial.info.previews, info.previews);
}

#[test]
fn files_that_are_not_raws_are_none() {
    assert!(preview_from_file(&mut Cursor::new(Vec::<u8>::new()), 640).is_none());
    let garbage: Vec<u8> = (0..1_000_000u64).map(|i| (i * 7919 % 256) as u8).collect();
    assert!(preview_from_file(&mut Cursor::new(&garbage), 640).is_none());
    // A NEF without a JPEG preview has none to read.
    let file = nef_with_previews(0, &[], 0);
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
}

#[test]
fn a_preview_smaller_than_asked_for_is_none() {
    // Read in pieces, a reader that misses a larger preview gives a smaller
    // one instead of an error. One smaller than the thumbnail is read whole,
    // where a larger one may be found.
    let file = nef_with_previews(3 << 20, &[([160, 120], 3_000)], 0);
    let info = crate::open(&file).unwrap();
    assert!(crate::preview_reaching(&info, &file, 640).is_ok());
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
}

/// An EOS-1D's TIF with a 640-pixel preview after its directories, well
/// within the parts read. Its variant is not on the list: none of the
/// archive's has a preview to compare.
fn canon_tif_with_a_preview() -> (Vec<u8>, Vec<u8>) {
    let preview = jpeg(640, 480, 10_000);
    let long = |v: usize| (v as u32).to_le_bytes().to_vec();
    let build = |at: usize| {
        let more = [(513, 4, 1, long(at)), (514, 4, 1, long(preview.len()))];
        crate::container::cr2::tests::canon_tif_with(&more).0
    };
    let mut file = build(build(0).len());
    file.extend(&preview);
    (file, preview)
}

#[test]
fn formats_not_checked_against_whole_reads_are_none() {
    // A variant the list of those compared with whole-file reads refuses is
    // read whole, though its preview and header are within the parts read.
    let (file, preview) = canon_tif_with_a_preview();
    let info = crate::open(&file).unwrap();
    assert_eq!(info.variant, crate::Variant::CanonTif);
    assert!(!checked(info.variant));
    assert_eq!(
        crate::preview_reaching(&info, &file, 640).unwrap().as_ref(),
        preview
    );
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
    assert!(largest_preview_from_file(&mut Cursor::new(&file)).is_none());
    assert!(header_from_file(&mut Cursor::new(&file)).is_none());
    // Asked for any variant, each is read in pieces as from the whole file.
    let read = in_pieces(&mut Cursor::new(&file), 640, |_| true).unwrap();
    assert_eq!(read.preview, preview);
    assert_eq!(facts(&read.info), facts(&info));
    let largest = largest_in_pieces(&mut Cursor::new(&file), |_| true).unwrap();
    assert_eq!(largest.preview, preview);
}

#[test]
fn a_frame_header_past_a_candidate_s_start_is_read() {
    // The full-size JPEG's EXIF fills the part of it read first, so its size
    // is only known once more of it is read. The 640-pixel one is chosen, as
    // from the whole file, not the full-size one.
    let jpegs = vec![
        jpeg(640, 424, 40_000),
        jpeg_after_app(4928, 3264, 65_533, 900_000),
    ];
    let file = nef_with_jpegs(3 << 20, jpegs, 0);
    let info = crate::open(&file).unwrap();
    let whole = crate::preview_reaching(&info, &file, 640).unwrap();
    let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert_eq!(partial.preview, whole.as_ref());
    assert!(partial.read < file.len() as u64 / 4);
}

#[test]
fn more_candidates_than_are_read_are_none() {
    // Sixteen full-size JPEGs, then the 640-pixel one the whole file's read
    // chooses: not read before choosing, so the file is read whole.
    let mut sizes = vec![([4928, 3264], 1_000); 16];
    sizes.push(([640, 424], 1_000));
    let file = nef_with_previews(3 << 20, &sizes, 0);
    let info = crate::open(&file).unwrap();
    assert!(crate::preview_reaching(&info, &file, 640).unwrap().len() < 2_000);
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
}

#[test]
fn a_preview_of_another_shape_is_not_taken_for_the_largest() {
    // The full-size JPEG starts past the head, so its size isn't known when
    // the file is first opened; a 4:3 preview within the head must not be
    // taken for the largest and chosen, where the whole file's read rejects
    // it for its shape.
    let file = nef_with_previews(0, &[([640, 480], 600_000), ([4928, 3264], 900_000)], 0);
    let info = crate::open(&file).unwrap();
    let whole = crate::preview_reaching(&info, &file, 640).unwrap();
    let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert_eq!(partial.preview, whole.as_ref());
}

#[test]
fn a_candidate_read_whole_without_a_frame_header_is_left_out() {
    // A JPEG's start and an EXIF segment, without a frame: the whole file's
    // read leaves it out, and so does the read in pieces.
    let mut stub = vec![0xff, 0xd8, 0xff, 0xe1, 0, 8];
    stub.extend([0; 6]);
    stub.extend([0xff, 0xd9]);
    let jpegs = vec![stub, jpeg(640, 424, 40_000), jpeg(4928, 3264, 900_000)];
    let file = nef_with_jpegs(3 << 20, jpegs, 0);
    let info = crate::open(&file).unwrap();
    let whole = crate::preview_reaching(&info, &file, 640).unwrap();
    let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert_eq!(partial.preview, whole.as_ref());
}

/// The header facts read alone are those read from the whole file: camera,
/// variant, size, crop and orientation, the frame taken from the largest
/// preview's size included; a little of the file is read. This NEF has no
/// exposure or lens tags, so those compare empty: real files are compared by
/// `rawmakase-decode`'s `photo_info_from_the_header_is_the_whole_file_s`.
#[test]
fn header_facts_read_in_pieces_are_the_whole_file_s() {
    let file = nef_with_previews(3 << 20, &sizes(), 0);
    let whole = crate::open(&file).unwrap();
    let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&partial.info), facts(&whole));
    assert!(partial.read < HEAD + TAIL + 3 * (64 << 10) + 1);
    assert!(header_from_file(&mut Cursor::new(Vec::<u8>::new())).is_none());
}

/// The header facts photo info and thumbnails are made of, and the levels
/// a reader takes from its directories, for comparing a read in pieces with
/// the whole file's.
fn facts(info: &crate::RawInfo) -> impl PartialEq + std::fmt::Debug + '_ {
    (
        (
            info.variant,
            &info.make,
            &info.model,
            &info.file_make,
            &info.file_model,
            &info.lens,
        ),
        (
            info.width,
            info.height,
            info.margins,
            info.frame,
            info.aspect,
            info.flip,
        ),
        [
            info.iso,
            info.shutter,
            info.aperture,
            info.focal,
            info.focal_35mm,
        ],
        (info.lens_id, info.lens_info),
        (
            info.cam_mul,
            info.image_size,
            &info.camera_look,
            info.aspect_marker,
        ),
    )
}

/// [`jpeg`] with a camera's EXIF before its frame header: turned (an
/// orientation of 6), at ISO 400 and 1/250 s.
fn jpeg_with_exif(w: u16, h: u16, body: usize) -> Vec<u8> {
    let exposure = [1u32.to_le_bytes(), 250u32.to_le_bytes()].concat();
    let exif = tiff(
        b"II*\0",
        LE,
        vec![short(LE, 274, &[6])],
        vec![E(33434, 5, exposure), short(LE, 34855, &[400])],
        &[],
    );
    let plain = jpeg(w, h, body);
    let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
    j.extend((2 + 6 + exif.len() as u16).to_be_bytes());
    j.extend(b"Exif\0\0");
    j.extend(exif);
    j.extend(&plain[2..]);
    j
}

/// A RAF as a camera lays it out: the header, a JPEG of `jpeg` bytes after
/// its frame header with the EXIF, the records, then the raw data, a TIFF
/// whose directory has `raw` more entries, and 3 MB of 16-bit samples.
fn raf_like_a_camera_s(jpeg: usize, raw: &[(u16, Vec<u32>)]) -> Vec<u8> {
    let mut e = entries(8, 6, 14);
    e.extend(raw.iter().cloned());
    raf_with_jpeg(
        "X-T9",
        &jpeg_with_exif(1920, 1280, jpeg),
        &records(false),
        &block(&e, &vec![0x55; 3 << 20]),
        0,
    )
}

/// A RAF's records and raw data directory follow its embedded JPEG, past
/// the file's start: they are read where the header's pointers say, and its
/// EXIF from the JPEG.
#[test]
fn a_raf_s_records_and_raw_directory_after_its_jpeg_are_read() {
    let file = raf_like_a_camera_s(900_000, &[]);
    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.variant, crate::Variant::RafUnpacked);
    // From the records, the raw directory and the JPEG's EXIF.
    assert_eq!(whole.recommended_crop, Some([2, 3, 6, 4]));
    assert_eq!(whole.cam_mul, [2., 1., 1.5, 1.]);
    assert_eq!((whole.flip, whole.iso), (crate::geometry::flip(6), 400.));
    let header = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&header.info), facts(&whole));
    assert_eq!(header.info.recommended_crop, whole.recommended_crop);
    assert!(
        header.read < HEAD + TAIL + 3 * (64 << 10),
        "{}",
        header.read
    );
    let preview = crate::preview_reaching(&whole, &file, 640).unwrap();
    let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
    assert_eq!(partial.preview, preview.as_ref());
    assert_eq!(facts(&partial.info), facts(&whole));
    assert!(partial.read < file.len() as u64 / 2);
    let largest = largest_preview_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(largest.preview, preview.as_ref());
}

#[test]
fn an_older_raf_s_records_after_its_jpeg_are_read() {
    // Samples right after the records, their size in record 0x100.
    let size = [2u16.to_be_bytes(), 4u16.to_be_bytes()].concat();
    let file = raf_with_jpeg(
        "FinePix S1000",
        &jpeg_with_exif(1600, 1200, 900_000),
        &[(0x100, size)],
        &vec![0x55; 3 << 20],
        0,
    );
    let whole = crate::open(&file).unwrap();
    assert_eq!([whole.raw_width, whole.raw_height], [4, 2]);
    let header = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&header.info), facts(&whole));
    assert!(header.read < HEAD + TAIL + 3 * (64 << 10));
}

#[test]
fn a_raf_s_raw_directory_values_past_its_start_are_read() {
    // A value of 80 KB before the white balances in the raw directory: they
    // are past the part of the raw data read first, and read once the
    // directory says where the samples start.
    let file = raf_like_a_camera_s(900_000, &[(0xf00b, vec![7; 20_000])]);
    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.cam_mul, [2., 1., 1.5, 1.]);
    let header = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&header.info), facts(&whole));
    assert_eq!(header.info.presets.d65, whole.presets.d65);
}

#[test]
fn a_raf_whose_records_are_longer_than_a_part_is_none() {
    let mut r = records(false);
    r.extend((0..20).map(|i| (0x9000 + i, vec![0; 60_000])));
    let file = raf_with_jpeg(
        "X-T9",
        &jpeg_with_exif(1920, 1280, 900_000),
        &r,
        &block(&entries(8, 6, 14), &vec![0x55; 3 << 20]),
        0,
    );
    const { assert!(20 * 60_000 > MAX_PART) };
    assert!(crate::open(&file).is_ok());
    assert!(header_from_file(&mut Cursor::new(&file)).is_none());
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
}

/// A CR2 as the older bodies lay it out, each directory after the image
/// before it: IFD0 (with the EXIF and a maker note) and the camera's JPEG
/// `full`, a directory and its thumbnail, a directory and 1 MB standing in
/// for its small uncompressed image, then the directory of the sensor data,
/// `gap` bytes, the 8 × 8 mosaic's strip with `strip` put after its first two
/// bytes, and 3 MB standing in for the rest of a camera's.
fn cr2_of_an_older_body(full: &[u8], gap: usize, strip: &[u8]) -> Vec<u8> {
    let image: Vec<u16> = (0..64).map(|i| i * 40).collect();
    let coded = crate::codec::ljpeg::tests::encode(&image, 8, 12, 1);
    let coded = [&coded[..2], strip, &coded[2..]].concat();
    let thumbnail = jpeg(160, 120, 3_000);
    let long = |v: usize| (v as u32).to_le_bytes().to_vec();
    // SensorInfo (8 × 8, all of it visible) and LensModel.
    let note: [Entry; 2] = [
        (0x00e0, 3, 9, shorts(&[18, 8, 8, 0, 0, 0, 0, 7, 7])),
        (0x0095, 2, 14, b"EF50mm f/1.8\0\0".to_vec()),
    ];
    // Where the JPEG, the thumbnail, the strip and the three later
    // directories land: placed in two passes.
    let mut at = [0usize; 6];
    let mut f = Vec::new();
    for _ in 0..2 {
        f = b"II*\0\x10\0\0\0CR\x02\0\0\0\0\0".to_vec();
        let note_at = put_ifd(&mut f, &note, 0);
        let note_len = f.len() as u32 - note_at;
        // The EXIF directory: the ISO speed and the maker note just written.
        let exif = f.len();
        f.extend(2u16.to_le_bytes());
        f.extend([34855u16.to_le_bytes(), 3u16.to_le_bytes()].concat());
        f.extend([1u32.to_le_bytes(), 400u32.to_le_bytes()].concat());
        f.extend([37500u16.to_le_bytes(), 7u16.to_le_bytes()].concat());
        f.extend([note_len.to_le_bytes(), note_at.to_le_bytes()].concat());
        f.extend(0u32.to_le_bytes());
        let ifd0 = put_ifd(
            &mut f,
            &[
                (256, 3, 1, shorts(&[3000])),
                (257, 3, 1, shorts(&[2000])),
                (271, 2, 6, b"Canon\0".to_vec()),
                (272, 2, 13, b"Canon EOS T1\0".to_vec()),
                (273, 4, 1, long(at[0])),
                (274, 3, 1, shorts(&[6])),
                (279, 4, 1, long(full.len())),
                (34665, 4, 1, long(exif)),
            ],
            at[3] as u32,
        );
        f[4..8].copy_from_slice(&ifd0.to_le_bytes());
        at[0] = f.len();
        f.extend(full);
        at[3] = put_ifd(
            &mut f,
            &[(513, 4, 1, long(at[1])), (514, 4, 1, long(thumbnail.len()))],
            at[4] as u32,
        ) as usize;
        at[1] = f.len();
        f.extend(&thumbnail);
        at[4] = put_ifd(&mut f, &[(259, 3, 1, shorts(&[1]))], at[5] as u32) as usize;
        f.resize(f.len() + (1 << 20), 0x55);
        let raw = [(273, 4, 1, long(at[2])), (279, 4, 1, long(coded.len()))];
        at[5] = put_ifd(&mut f, &raw, 0) as usize;
        f.resize(f.len() + gap, 0x55);
        at[2] = f.len();
        f.extend(&coded);
        f.resize(f.len() + (3 << 20), 0x55);
    }
    f
}

/// An older CR2's later directories each follow an image, megabytes into
/// the file, and the sensor data's size is in its strip's headers: each is
/// read once the directory before it says where it is.
#[test]
fn a_cr2_s_later_directories_and_strip_headers_are_read() {
    let full = jpeg(3000, 2000, 700_000);
    // The strip right after its directory, and 200 KB after it.
    for gap in [0, 200_000] {
        let file = cr2_of_an_older_body(&full, gap, &[]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.variant, crate::Variant::Cr2LosslessJpeg);
        assert_eq!([whole.width, whole.height], [8, 8]);
        assert_eq!((whole.lens.as_str(), whole.iso), ("EF 50mm f/1.8", 400.));
        assert_eq!(whole.previews.len(), 2);
        let header = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(facts(&header.info), facts(&whole));
        assert!(
            header.read < HEAD + TAIL + 5 * (64 << 10),
            "{}",
            header.read
        );
        let preview = crate::preview_reaching(&whole, &file, 640).unwrap();
        assert_eq!(preview.as_ref(), full);
        let partial = preview_from_file(&mut Cursor::new(&file), 640).unwrap();
        assert_eq!(partial.preview, preview.as_ref());
        assert_eq!(facts(&partial.info), facts(&whole));
        assert!(partial.read < file.len() as u64 / 2);
    }
}

#[test]
fn a_cr2_whose_strip_headers_are_longer_than_the_part_read_is_none() {
    // Two comments of 40 KB before the strip's tables and frame: read whole
    // they are skipped; cut at the part read, the headers would end in zeros.
    let mut comment = vec![0xff, 0xfe];
    comment.extend(40_000u16.to_be_bytes());
    comment.resize(40_002, b'c');
    let file = cr2_of_an_older_body(&jpeg(3000, 2000, 700_000), 0, &comment.repeat(2));
    assert_eq!([crate::open(&file).unwrap().width, 8], [8, 8]);
    assert!(header_from_file(&mut Cursor::new(&file)).is_none());
    assert!(preview_from_file(&mut Cursor::new(&file), 640).is_none());
    // One comment leaves them within the part read.
    let file = cr2_of_an_older_body(&jpeg(3000, 2000, 700_000), 0, &comment);
    assert!(header_from_file(&mut Cursor::new(&file)).is_some());
}

/// Some Olympus compacts store a JPEG after their two fields of sensor
/// data, listed by no directory: its first bytes are read where the fields
/// end, so that it is found as in the whole file.
#[test]
fn an_orf_s_jpeg_after_its_sensor_data_is_found() {
    use crate::container::orf::tests::orf;
    // 1000 × 1000 samples of 12 bits in two fields from byte 8, each from a
    // 2 KiB boundary, then the JPEG at the next one.
    let field = 500 * 1500usize;
    let at = (8 + field.next_multiple_of(2048) + field).next_multiple_of(2048);
    let mut strip = vec![0x55; at - 8];
    strip.extend(jpeg(640, 480, 100_000));
    let file = orf([1000, 1000], 12, &strip, vec![short(LE, 262, &[2])], None);
    let info = crate::open(&file).unwrap();
    assert_eq!(info.variant, crate::Variant::OrfPacked);
    assert_eq!(info.previews.len(), 1);
    assert_eq!(info.previews[0].offset, at as u64);
    let whole = crate::preview_reaching(&info, &file, 640).unwrap();
    let partial = in_pieces(&mut Cursor::new(&file), 640, |_| true).unwrap();
    assert_eq!(partial.preview, whole.as_ref());
    assert!(partial.read < file.len() as u64 / 2);
}

/// A CR3's white balance and levels are in its timed metadata, after the
/// images: the sample is read where the `moov` box's tables say, not taken
/// for a file without them.
#[test]
fn a_cr3_s_timed_metadata_after_its_images_is_read() {
    // Two timed tracks put the images and the metadata 1 MiB in; 200 KB
    // more stand for the rest of the file.
    let mut file = crate::container::cr3::tests::cr3_built(true, false, None, 2);
    file.resize(file.len() + 200_000, 0);
    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.cam_mul, [2048., 1024., 1536., 1024.]);
    let header = header_from_file(&mut Cursor::new(&file)).unwrap();
    assert_eq!(facts(&header.info), facts(&whole));
    assert_eq!(header.info.presets.d65, whole.presets.d65);
    assert!(header.read < file.len() as u64);
}

/// A NEF is High Efficiency by the first bytes of its sensor data: they are
/// read where the raw image's directory says, not taken for another coding.
#[test]
fn a_nef_s_coding_is_read_from_the_start_of_its_sensor_data() {
    let stream = crate::codec::nikon_he::tests::blank_codestream(64, 64);
    // A maker note record of 600 KB puts the data past the file's start,
    // and 200 KB after it stand for the rest of a camera's.
    let note = [
        (0x003d, 3, shorts(&[1008; 4])),
        (0x0e10, 7, vec![0x55; 600_000]),
    ];
    let mut file = nef("NIKON Z 9", 64, 64, 14, 34713, &note, &stream);
    file.resize(file.len() + 200_000, 0x55);
    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.variant, crate::Variant::NefHighEfficiency);
    let mut cursor = Cursor::new(&file);
    let mut sparse = Sparse::new(&mut cursor).unwrap();
    let read = super::header_in_pieces(&mut sparse, |_| true).unwrap();
    assert_eq!(facts(&read), facts(&whole));
    assert!(sparse.read < file.len() as u64);
}

/// Cut short or damaged, the files whose containers name parts of their own
/// make nothing panic, and the parts asked for end. What is read of them is
/// not looked at: a damaged file may still read, or be read whole.
#[test]
fn truncated_and_damaged_files_do_not_panic() {
    let stream = crate::codec::nikon_he::tests::blank_codestream(64, 64);
    let note = [(0x0e10, 7, vec![0x55; 600_000])];
    let mut high_efficiency = nef("NIKON Z 9", 64, 64, 14, 34713, &note, &stream);
    high_efficiency.resize(high_efficiency.len() + 200_000, 0x55);
    let files = [
        raf_like_a_camera_s(600_000, &[(0xf00b, vec![7; 20_000])]),
        cr2_of_an_older_body(&jpeg(3000, 2000, 600_000), 200_000, &[]),
        crate::container::cr3::tests::cr3_built(true, false, None, 2),
        high_efficiency,
        nef_with_previews(1 << 20, &sizes(), 1 << 20),
    ];
    let read = |file: &[u8]| {
        let _ = crate::variant::header_parts(file);
        let _ = header_from_file(&mut Cursor::new(file));
        let _ = preview_from_file(&mut Cursor::new(file), 640);
    };
    for file in &files {
        // Every length of its first bytes, then lengths across the file.
        let ends = (0..512).chain((1..=64).map(|i| file.len() * i / 64 - 1));
        for end in ends {
            read(&file[..end]);
        }
        // Pointers and counts turned to the largest values: in its first
        // bytes, and at the start of each part its container names in the
        // whole file (its records, directories and values, megabytes in).
        let named = crate::variant::header_parts(file).unwrap_or_default();
        let named = named
            .iter()
            .flat_map(|&(at, _)| (at as usize..at as usize + 32).step_by(4));
        for at in (0..256).step_by(3).chain(named.take(240)) {
            let mut damaged = file.clone();
            let end = (at + 4).min(damaged.len());
            damaged[at.min(end)..end].fill(0xff);
            read(&damaged);
        }
    }
}

/// A SubIFDs entry may name a quarter of a million places that hold no
/// directory: only so many are looked at, in a file read whole or in pieces.
#[test]
fn directories_that_are_not_there_are_followed_up_to_a_limit() {
    let nowhere: Vec<u32> = (0..100_000).map(|i| 0x4000_0000 + 16 * i).collect();
    let file = tiff(b"II*\0", LE, vec![long(LE, 330, &nowhere)], vec![], &[]);
    let t = crate::container::tiff::TiffFile::parse(&file, 0).unwrap();
    assert_eq!(t.ifds.len(), 1);
    // IFD0, its value, and the places looked at.
    let parts = crate::container::tiff::parts(&file, 0, u64::MAX);
    assert!(parts.len() <= 2 + 4 * 64, "{}", parts.len());
    assert!(header_from_file(&mut Cursor::new(&file)).is_none());
}

/// The largest preview read in pieces is the one the whole file gives: past
/// the head, behind a large EXIF segment, and where a smaller one of another
/// shape sits within the head before it (whose size the first open knows,
/// the largest's only once its frame is read).
#[test]
fn the_largest_preview_read_in_pieces_is_the_whole_file_s() {
    let files = [
        nef_with_previews(3 << 20, &sizes(), 0),
        nef_with_jpegs(
            3 << 20,
            vec![
                jpeg(640, 424, 40_000),
                jpeg_after_app(4928, 3264, 65_533, 900_000),
            ],
            0,
        ),
        nef_with_previews(0, &[([640, 480], 600_000), ([4928, 3264], 900_000)], 0),
    ];
    for file in files {
        let info = crate::open(&file).unwrap();
        let whole = crate::preview(&info, &file).unwrap();
        let partial = largest_preview_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.preview, whole.as_ref());
        assert!(partial.read < file.len() as u64);
    }
}

/// Develop's placeholder previews read in pieces are the ones the whole file
/// gives: the smaller one without the largest, then the largest, from one
/// read of the header; none smaller when the largest is the only one that
/// reaches the edge.
#[test]
fn the_placeholder_s_previews_read_in_pieces_are_the_whole_file_s() {
    let file = nef_with_previews(3 << 20, &sizes(), 0);
    let info = crate::open(&file).unwrap();
    let mut previews = placeholder_previews_from_file(Cursor::new(&file)).unwrap();
    let smaller = previews.smaller(600).unwrap();
    assert_eq!(
        smaller,
        crate::smaller_preview_reaching(&info, &file, 600)
            .unwrap()
            .as_ref()
    );
    assert_eq!(
        crate::preview::jpeg_size(&smaller, 0, smaller.len() as u64),
        Some([640, 424])
    );
    assert!(previews.read() < 1 << 20, "{}", previews.read());
    let largest = previews.largest().unwrap();
    assert_eq!(
        largest.preview,
        crate::preview(&info, &file).unwrap().as_ref()
    );
    // The header was read once for both.
    let alone = largest_preview_from_file(&mut Cursor::new(&file))
        .unwrap()
        .read;
    assert_eq!(largest.read, alone);
    assert!(crate::smaller_preview_reaching(&info, &file, 1000).is_none());
    // Without a smaller preview, the largest costs what it cost alone.
    let mut previews = placeholder_previews_from_file(Cursor::new(&file)).unwrap();
    assert!(previews.smaller(1000).is_none());
    let only = previews.largest().unwrap();
    assert_eq!(only.preview, largest.preview);
    assert_eq!(only.read, alone);
}

#[test]
fn each_byte_is_read_once() {
    let file: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
    let mut cursor = Cursor::new(&file);
    let mut s = Sparse::new(&mut cursor).unwrap();
    s.fill(100, 100).unwrap();
    s.fill(150, 100).unwrap();
    s.fill(50, 300).unwrap();
    s.fill(9_990, 100).unwrap();
    assert_eq!(s.read, 300 + 10);
    assert_eq!(s.filled, [(50, 350), (9_990, 10_000)]);
    assert_eq!(&s.bytes[50..350], &file[50..350]);
    assert!(s.bytes[350..9_990].iter().all(|b| *b == 0));
}

/// Every RAW in `RAWMAKASE_PARTIAL_FIXTURES` (searched recursively), of any
/// format, read in pieces and whole. Its header: prints for each variant how
/// many gave the same header facts (all of [`crate::RawInfo`], the plan for
/// decoding included), how many others and how many only read whole. Its
/// preview for a 640-pixel thumbnail, where it has one: how many gave the
/// same preview, how many another and how many only read whole; and the
/// largest preview, as Develop's placeholder reads it, and the smaller one it
/// shows first (reaching 1280 pixels). Then how much of the
/// files was read for the previews and for the headers alone. Fails if a
/// format [`checked`] accepts gives another preview or other header facts; a
/// format may be added there once none of its files does.
#[test]
#[ignore = "Set RAWMAKASE_PARTIAL_FIXTURES to a folder of RAWs"]
fn real_files_give_the_same_preview_read_in_pieces() {
    use std::collections::BTreeMap;
    let dir = std::env::var_os("RAWMAKASE_PARTIAL_FIXTURES").expect("RAWMAKASE_PARTIAL_FIXTURES");
    let mut todo = vec![std::path::PathBuf::from(dir)];
    // Per variant: previews the same, another, read whole; then headers the
    // same, other, read whole.
    let mut tally: BTreeMap<String, [u32; 6]> = BTreeMap::new();
    let mut differ = Vec::new();
    let mut other_facts = Vec::new();
    let mut largest_same = 0;
    let (mut smaller_same, mut smaller_found) = (0, 0);
    let (mut total, mut read) = (0u64, 0u64);
    // What the headers alone take, as photo info reads them.
    let (mut header_total, mut header_read) = (0u64, 0u64);
    while let Some(path) = todo.pop() {
        if path.is_dir() {
            todo.extend(
                std::fs::read_dir(&path)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path()),
            );
            continue;
        }
        let Ok(file) = std::fs::read(&path) else {
            continue;
        };
        let Ok(info) = crate::open(&file) else {
            continue;
        };
        let counts = tally.entry(format!("{:?}", info.variant)).or_default();
        // The header, of every file that opens, with a preview or without.
        let mut cursor = Cursor::new(&file);
        let mut sparse = Sparse::new(&mut cursor).unwrap();
        match super::header_in_pieces(&mut sparse, |_| true) {
            Some(header) => {
                header_total += file.len() as u64;
                header_read += sparse.read;
                let (pieces, whole) = (format!("{header:#?}"), format!("{info:#?}"));
                if pieces == whole && header.camera_look == info.camera_look {
                    counts[3] += 1;
                } else {
                    counts[4] += 1;
                    eprintln!(
                        "other header facts: {} ({:?}) camera_look={:?} vs {:?}",
                        path.display(),
                        info.variant,
                        header.camera_look,
                        info.camera_look
                    );
                    // The first lines that differ.
                    for (a, b) in pieces
                        .lines()
                        .zip(whole.lines())
                        .filter(|(a, b)| a != b)
                        .take(8)
                    {
                        eprintln!("  in pieces: {}\n  whole:     {}", a.trim(), b.trim());
                    }
                    if checked(info.variant) || checked(header.variant) {
                        other_facts.push(path.display().to_string());
                    }
                }
            }
            None => counts[5] += 1,
        }
        let Ok(whole) = crate::preview_reaching(&info, &file, 640) else {
            continue;
        };
        match in_pieces(&mut Cursor::new(&file), 640, |_| true) {
            Some(p) if p.preview == whole.as_ref() && p.info.flip == info.flip => {
                counts[0] += 1;
                total += file.len() as u64;
                read += p.read;
            }
            Some(p) => {
                counts[1] += 1;
                eprintln!("another: {} ({:?})", path.display(), info.variant);
                if checked(info.variant) || checked(p.info.variant) {
                    differ.push(path.display().to_string());
                }
            }
            None => counts[2] += 1,
        }
        // The largest, as Develop's placeholder reads it, any format.
        if let Ok(whole) = crate::preview(&info, &file) {
            match largest_in_pieces(&mut Cursor::new(&file), |_| true) {
                Some(p) if p.preview == whole.as_ref() => largest_same += 1,
                Some(p) => {
                    eprintln!("another largest: {} ({:?})", path.display(), info.variant);
                    if checked(info.variant) || checked(p.info.variant) {
                        differ.push(path.display().to_string());
                    }
                }
                None => {}
            }
        }
        // The smaller one the placeholder shows first, from the same read of
        // the header as the largest after it.
        if let Some(mut p) = super::previews_in_pieces(Cursor::new(&file), |_| true) {
            let whole = crate::smaller_preview_reaching(&info, &file, 1280);
            if p.smaller(1280).as_deref() == whole.as_deref() {
                smaller_same += 1;
                if whole.is_some() {
                    smaller_found += 1;
                }
            } else {
                eprintln!("another smaller: {} ({:?})", path.display(), info.variant);
                if checked(info.variant) || checked(p.info.variant) {
                    differ.push(path.display().to_string());
                }
            }
        }
    }
    eprintln!("largest previews the same: {largest_same}");
    eprintln!("smaller previews the same: {smaller_same} ({smaller_found} found)");
    for (variant, [same, other, whole, facts, other_facts, facts_whole]) in &tally {
        eprintln!(
            "{variant}: same {same}, another {other}, read whole {whole}; \
             headers: same {facts}, other {other_facts}, read whole {facts_whole}"
        );
    }
    eprintln!(
        "read {read} of {total} bytes ({:.1} %) for the same previews",
        read as f64 * 100. / total.max(1) as f64
    );
    eprintln!(
        "read {header_read} of {header_total} bytes ({:.1} %) for the headers",
        header_read as f64 * 100. / header_total.max(1) as f64
    );
    assert!(
        differ.is_empty(),
        "another preview in a checked format: {differ:?}"
    );
    assert!(
        other_facts.is_empty(),
        "other header facts in a checked format: {other_facts:?}"
    );
}

/// Helper: writes an ASCII TIFF entry.
fn ascii_e(tag: u16, text: &str) -> E {
    crate::container::test_tiff::ascii(tag, text)
}

/// Deterministic partial-read invariant across every touched format:
/// `header_from_file` reads the exact same `camera_look` as `open` even when
/// the maker note (or DNGPrivateData / CR3 moov) sits past `HEAD` (512 KiB),
/// is larger than `SHORT_VALUE` (64 KiB), or stores its look value out-of-line
/// at a file-absolute offset outside `0x927c`.
#[test]
fn partial_header_reads_camera_look_for_every_touched_format() {
    use crate::container::test_tiff::{offsets, point};

    // --- 1. NEF: Nikon MakerNote > 64 KiB past HEAD ---
    {
        let mut pc = b"0310\x01\x02\x03\x04MONOCHROME".to_vec();
        pc.resize(28, 0);
        let mut note = b"Nikon\0\x02\x10\0\0II*\0\x08\0\0\0".to_vec();
        note.extend(1u16.to_le_bytes());
        note.extend(0x0023u16.to_le_bytes());
        note.extend(7u16.to_le_bytes());
        note.extend((pc.len() as u32).to_le_bytes());
        note.extend(26u32.to_le_bytes());
        note.extend(0u32.to_le_bytes());
        note.extend(&pc);
        note.resize(80_000, 0);
        let pad = vec![0x55u8; 600_000];
        let raw_data = vec![0u8; 4 * 4 * 2];
        let tail_pad = vec![0x33u8; 100_000];
        let at = offsets(&[&pad, &raw_data, &note, &tail_pad]);
        let ifd0 = vec![
            ascii_e(271, "NIKON CORPORATION"),
            ascii_e(272, "NIKON Z f"),
            long(LE, 254, &[0]),
            long(LE, 256, &[4]),
            long(LE, 257, &[4]),
            short(LE, 258, &[14]),
            short(LE, 259, &[1]),
            short(LE, 262, &[32803]),
            long(LE, 273, &[at[1]]),
            long(LE, 279, &[raw_data.len() as u32]),
        ];
        let exif = vec![E(0x927c, 7, vec![0; note.len()])];
        let mut file = tiff(
            b"II*\0",
            LE,
            ifd0,
            exif,
            &[&pad, &raw_data, &note, &tail_pad],
        );
        point(&mut file, LE, 0x927c, note.len(), at[2]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Monochrome"));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 2. ARW: Sony MakerNote past HEAD with file-absolute 0xB020 and 0x2049 outside 0x927c ---
    {
        let pad1 = vec![0x55u8; 600_000];
        let pad2 = vec![0x44u8; 100_000];
        let raw_data = vec![0u8; 4 * 4 * 2];
        let style_bytes = b"Autumnleaves\0".to_vec();
        let marker_bytes: Vec<u8> = [(235u32, 100u32), (1, 1)]
            .iter()
            .flat_map(|&(n, d)| n.to_le_bytes().into_iter().chain(d.to_le_bytes()))
            .collect();
        let tail_pad = vec![0x33u8; 100_000];
        // Placeholder note to compute offsets: 12-byte header + 2-entry IFD (30 bytes).
        let note_len = 12 + 2 + 2 * 12 + 4;
        let dummy_note = vec![0u8; note_len];
        let at = offsets(&[
            &pad1,
            &raw_data,
            &dummy_note,
            &pad2,
            &style_bytes,
            &marker_bytes,
            &tail_pad,
        ]);
        let style_offset = at[4];
        let marker_offset = at[5];
        let mut note = b"SONY DSC \0\0\0".to_vec();
        note.extend(2u16.to_le_bytes());
        note.extend(0x2049u16.to_le_bytes());
        note.extend(5u16.to_le_bytes());
        note.extend(2u32.to_le_bytes());
        note.extend(marker_offset.to_le_bytes());
        note.extend(0xb020u16.to_le_bytes());
        note.extend(2u16.to_le_bytes());
        note.extend((style_bytes.len() as u32).to_le_bytes());
        note.extend(style_offset.to_le_bytes());
        note.extend(0u32.to_le_bytes());
        assert_eq!(note.len(), note_len);
        let ifd0 = vec![
            ascii_e(271, "SONY"),
            ascii_e(272, "ILCE-7M4"),
            long(LE, 254, &[0]),
            long(LE, 256, &[4]),
            long(LE, 257, &[4]),
            short(LE, 258, &[14]),
            short(LE, 259, &[1]),
            short(LE, 262, &[32803]),
            long(LE, 273, &[at[1]]),
            long(LE, 279, &[raw_data.len() as u32]),
        ];
        let exif = vec![E(0x927c, 7, vec![0; note.len()])];
        let mut file = tiff(
            b"II*\0",
            LE,
            ifd0,
            exif,
            &[
                &pad1,
                &raw_data,
                &note,
                &pad2,
                &style_bytes,
                &marker_bytes,
                &tail_pad,
            ],
        );
        point(&mut file, LE, 0x927c, note.len(), at[2]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Autumn Leaves"));
        assert!((whole.aspect_marker.unwrap() - 2.35).abs() < 1e-5);
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
        assert_eq!(partial.info.aspect_marker, whole.aspect_marker);
    }

    // --- 3. CR2: Canon MakerNote past HEAD with out-of-line 0x00A0 outside 0x927c ---
    {
        let image: Vec<u16> = (0..64).map(|i| i * 40).collect();
        let strip = crate::codec::ljpeg::tests::encode(&image, 8, 12, 1);
        let pad1 = vec![0x55u8; 600_000];
        let pad2 = vec![0x44u8; 100_000];
        let tail_pad = vec![0x33u8; 100_000];
        let proc_vals = shorts(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x86]);
        let long_bytes = |v: usize| (v as u32).to_le_bytes().to_vec();
        let mut at = [0usize; 5]; // [strip, mn, proc, raw_ifd, exif]
        let mut f = Vec::new();
        for _ in 0..2 {
            f = b"II*\0\x10\0\0\0CR\x02\0\0\0\0\0".to_vec();
            let ifd0 = put_ifd(
                &mut f,
                &[
                    (271, 2, 6, b"Canon\0".to_vec()),
                    (272, 2, 7, b"EOS R5\0".to_vec()),
                    (34665, 4, 1, long_bytes(at[4])),
                ],
                at[3] as u32,
            );
            f[4..8].copy_from_slice(&ifd0.to_le_bytes());
            at[4] = f.len();
            // EXIF directory with MakerNote (0x927c) pointing to mn past HEAD.
            f.extend(1u16.to_le_bytes());
            f.extend(0x927cu16.to_le_bytes());
            f.extend(7u16.to_le_bytes());
            f.extend((2u32 + 12 + 4).to_le_bytes());
            f.extend((at[1] as u32).to_le_bytes());
            f.extend(0u32.to_le_bytes());
            f.extend(&pad1);
            at[0] = f.len();
            f.extend(&strip);
            at[3] = put_ifd(
                &mut f,
                &[
                    (273, 4, 1, long_bytes(at[0])),
                    (279, 4, 1, long_bytes(strip.len())),
                    (0xc5d8, 4, 1, long_bytes(1)),
                ],
                0,
            ) as usize;
            at[1] = f.len();
            // MakerNote IFD whose 0x00A0 points past pad2 (outside 0x927c).
            f.extend(1u16.to_le_bytes());
            f.extend(0x00a0u16.to_le_bytes());
            f.extend(3u16.to_le_bytes());
            f.extend(11u32.to_le_bytes());
            f.extend((at[2] as u32).to_le_bytes());
            f.extend(0u32.to_le_bytes());
            f.extend(&pad2);
            at[2] = f.len();
            f.extend(&proc_vals);
            f.extend(&tail_pad);
        }
        let whole = crate::open(&f).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Monochrome"));
        let partial = header_from_file(&mut Cursor::new(&f)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 4. CR3: moov box extending past HEAD (512 KiB) holding CMT3 Picture Style ---
    {
        let bx = |kind: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut v = ((8 + body.len()) as u32).to_be_bytes().to_vec();
            v.extend(kind);
            v.extend(body);
            v
        };
        let proc_vals: Vec<u8> = [0u16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x88]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let cmt1 = tiff(
            b"II*\0",
            LE,
            vec![ascii_e(271, "Canon"), ascii_e(272, "Canon EOS R6")],
            vec![],
            &[],
        );
        let cmt3 = tiff(b"II*\0", LE, vec![E(0x00a0, 3, proc_vals)], vec![], &[]);
        let canon_uuid: [u8; 16] = [
            0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b,
            0x6a, 0x48,
        ];
        let mut uuid_body = canon_uuid.to_vec();
        uuid_body.extend(bx(b"CMT1", &cmt1));
        // Push CMT3 past HEAD (512 KiB) inside moov while keeping moov < 1 MiB.
        uuid_body.extend(bx(b"free", &vec![0u8; 600_000]));
        uuid_body.extend(bx(b"CMT3", &cmt3));
        // Minimal raw track (CMP1 with lossless CRX header + stco/stsz pointing to mdat).
        let n = 4u16;
        let mut cmp1 = vec![0u8; 60];
        cmp1[0..2].copy_from_slice(&[0xff, 0]);
        cmp1[4..6].copy_from_slice(&0x100u16.to_be_bytes());
        for at in [8, 12, 16, 20] {
            cmp1[at..at + 4].copy_from_slice(&u32::from(n).to_be_bytes());
        }
        cmp1[24] = 14;
        cmp1[25] = 0x40;
        cmp1[28..32].copy_from_slice(&108u32.to_be_bytes());
        let mut craw_body = vec![0u8; 82];
        craw_body[24..26].copy_from_slice(&n.to_be_bytes());
        craw_body[26..28].copy_from_slice(&n.to_be_bytes());
        craw_body.extend(bx(b"CMP1", &cmp1));
        let sample = crate::codec::crx::tests::flat();
        let mut stsd = vec![0u8; 8];
        stsd[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd.extend(bx(b"CRAW", &craw_body));
        let mut stsz = vec![0u8; 12];
        stsz[8..12].copy_from_slice(&1u32.to_be_bytes());
        stsz.extend((sample.len() as u32).to_be_bytes());
        let mut stco = vec![0u8; 8];
        stco[4..8].copy_from_slice(&1u32.to_be_bytes());
        let ftyp = bx(b"ftyp", b"crx \0\0\0\x01crx isom");
        // Build moov twice to know mdat offset.
        let build_moov = |mdat_off: u32| {
            let mut co = stco.clone();
            co.extend(mdat_off.to_be_bytes());
            let stbl = bx(
                b"stbl",
                &[bx(b"stsd", &stsd), bx(b"stsz", &stsz), bx(b"stco", &co)].concat(),
            );
            let minf = bx(b"minf", &stbl);
            let mdia = bx(b"mdia", &minf);
            let trak = bx(b"trak", &mdia);
            bx(b"moov", &[bx(b"uuid", &uuid_body), trak].concat())
        };
        let moov0 = build_moov(0);
        let mdat_off = (ftyp.len() + moov0.len() + 8) as u32;
        let moov = build_moov(mdat_off);
        let mut mdat_body = sample;
        mdat_body.resize(200_000, 0);
        let mdat = bx(b"mdat", &mdat_body);
        let file = [ftyp, moov, mdat].concat();
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Fine Detail"));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 5. RAF: Fujifilm film simulation in embedded JPEG EXIF ---
    {
        let mut fuji_mn = b"FUJIFILM".to_vec();
        fuji_mn.extend(12u32.to_le_bytes());
        fuji_mn.extend(1u16.to_le_bytes());
        fuji_mn.extend(0x1401u16.to_le_bytes());
        fuji_mn.extend(3u16.to_le_bytes());
        fuji_mn.extend(1u32.to_le_bytes());
        fuji_mn.extend(0x0600u16.to_le_bytes());
        fuji_mn.extend([0, 0]);
        let exif = tiff(
            b"II*\0",
            LE,
            vec![short(LE, 274, &[1])],
            vec![E(0x927c, 7, fuji_mn)],
            &[],
        );
        let plain = jpeg(1920, 1280, 900_000);
        let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
        j.extend((2 + 6 + exif.len() as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(exif);
        j.extend(&plain[2..]);
        let e = entries(8, 6, 14);
        let file = raf_with_jpeg(
            "X-T5",
            &j,
            &records(false),
            &block(&e, &vec![0x55; 1 << 20]),
            0,
        );
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Classic Chrome"));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 6. ORF: Olympus MakerNote past HEAD with CameraSettings outside 0x927c & out-of-line 0x0520 ---
    {
        let pad1 = vec![0x55u8; 600_000];
        let pad2 = vec![0x44u8; 100_000];
        let pad3 = vec![0x66u8; 100_000];
        let tail_pad = vec![0x33u8; 100_000];
        let strip = vec![0u8; 4 * 4 * 2];
        // PictureMode 0x0520 with 3 shorts (> 4 bytes, so out-of-line!)
        let pm_bytes: Vec<u8> = [256u16, 2, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let main_len = 8 + 2 + 12 + 4; // OLYMP\0\x01\0 + 1-entry main IFD (offsets from TIFF header!)
        let cs_len = 2 + 12 + 4; // 1-entry CameraSettings IFD
        let at = offsets(&[
            &pad1,
            &strip,
            &vec![0u8; main_len],
            &pad2,
            &vec![0u8; cs_len],
            &pad3,
            &pm_bytes,
            &tail_pad,
        ]);
        let mut mn = b"OLYMP\0\x01\0".to_vec();
        mn.extend(1u16.to_le_bytes());
        mn.extend(0x2020u16.to_le_bytes());
        mn.extend(4u16.to_le_bytes());
        mn.extend(1u32.to_le_bytes());
        mn.extend(at[4].to_le_bytes());
        mn.extend(0u32.to_le_bytes());
        let mut cs = Vec::new();
        cs.extend(1u16.to_le_bytes());
        cs.extend(0x0520u16.to_le_bytes());
        cs.extend(3u16.to_le_bytes());
        cs.extend(3u32.to_le_bytes());
        cs.extend(at[6].to_le_bytes());
        cs.extend(0u32.to_le_bytes());
        let ifd0 = vec![
            ascii_e(271, "OLYMPUS CORPORATION"),
            ascii_e(272, "E-M1MarkIII"),
            long(LE, 256, &[4]),
            long(LE, 257, &[4]),
            short(LE, 258, &[16]),
            short(LE, 259, &[1]),
            long(LE, 273, &[at[1]]),
            long(LE, 279, &[strip.len() as u32]),
        ];
        let exif = vec![E(0x927c, 7, vec![0; mn.len()])];
        let mut file = tiff(
            b"IIRO",
            LE,
            ifd0,
            exif,
            &[&pad1, &strip, &mn, &pad2, &cs, &pad3, &pm_bytes, &tail_pad],
        );
        point(&mut file, LE, 0x927c, mn.len(), at[2]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Monotone"));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 7. PEF: Pentax AOC\0 MakerNote past HEAD with file-absolute out-of-line 0x004F ---
    {
        let pad1 = vec![0x55u8; 600_000];
        let pad2 = vec![0x44u8; 100_000];
        let tail_pad = vec![0x33u8; 100_000];
        let strip = vec![0u8; 4 * 4 * 2];
        let tone_bytes: Vec<u8> = [7u16, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mn_len = 6 + 2 + 12 + 4; // AOC\0II + 1-entry IFD
        let at = offsets(&[
            &pad1,
            &strip,
            &vec![0u8; mn_len],
            &pad2,
            &tone_bytes,
            &tail_pad,
        ]);
        let mut mn = b"AOC\0II".to_vec();
        mn.extend(1u16.to_le_bytes());
        mn.extend(0x004fu16.to_le_bytes());
        mn.extend(3u16.to_le_bytes());
        mn.extend(3u32.to_le_bytes());
        mn.extend(at[4].to_le_bytes());
        mn.extend(0u32.to_le_bytes());
        let ifd0 = vec![
            ascii_e(271, "PENTAX"),
            ascii_e(272, "PENTAX K-1"),
            long(LE, 256, &[4]),
            long(LE, 257, &[4]),
            short(LE, 258, &[12]),
            short(LE, 259, &[1]),
            short(LE, 262, &[32803]),
            long(LE, 273, &[at[1]]),
            long(LE, 279, &[strip.len() as u32]),
        ];
        let exif = vec![E(0x927c, 7, vec![0; mn.len()])];
        let mut file = tiff(
            b"II*\0",
            LE,
            ifd0,
            exif,
            &[&pad1, &strip, &mn, &pad2, &tone_bytes, &tail_pad],
        );
        point(&mut file, LE, 0x927c, mn.len(), at[2]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Reversal Film"));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }

    // --- 8. DNG: DNGPrivateData > 64 KiB past HEAD (Fujifilm MakN) ---
    {
        let mut fuji_note = b"FUJIFILM".to_vec();
        fuji_note.extend(12u32.to_le_bytes());
        fuji_note.extend(1u16.to_le_bytes());
        fuji_note.extend(0x1401u16.to_le_bytes());
        fuji_note.extend(3u16.to_le_bytes());
        fuji_note.extend(1u32.to_le_bytes());
        fuji_note.extend(0x0800u16.to_le_bytes());
        fuji_note.extend([0, 0]);
        let mut priv_data = b"Adobe\0MakN".to_vec();
        priv_data.extend((fuji_note.len() as u32 + 6).to_be_bytes());
        priv_data.extend(b"II\0\0\0\0");
        priv_data.extend(&fuji_note);
        priv_data.resize(80_000, 0);
        let pad1 = vec![0x55u8; 600_000];
        let raw_data = vec![0u8; 4 * 2 * 2];
        let tail_pad = vec![0x33u8; 100_000];
        let at = offsets(&[&pad1, &raw_data, &priv_data, &tail_pad]);
        let ifd0 = vec![
            long(LE, 254, &[0]),
            long(LE, 256, &[4]),
            long(LE, 257, &[2]),
            short(LE, 258, &[16]),
            short(LE, 259, &[1]),
            short(LE, 262, &[32803]),
            ascii_e(271, "FUJIFILM"),
            ascii_e(272, "X-T5"),
            long(LE, 273, &[at[1]]),
            long(LE, 279, &[raw_data.len() as u32]),
            short(LE, 33421, &[2, 2]),
            E(33422, 1, vec![0, 1, 1, 2]),
            E(50706, 1, vec![1, 4, 0, 0]),
            E(50740, 7, vec![0; priv_data.len()]),
        ];
        let mut file = tiff(
            b"II*\0",
            LE,
            ifd0,
            vec![],
            &[&pad1, &raw_data, &priv_data, &tail_pad],
        );
        point(&mut file, LE, 50740, priv_data.len(), at[2]);
        let whole = crate::open(&file).unwrap();
        assert_eq!(whole.camera_look.as_deref(), Some("Classic Neg."));
        let partial = header_from_file(&mut Cursor::new(&file)).unwrap();
        assert_eq!(partial.info.camera_look, whole.camera_look);
    }
}

/// When a maker note or DNGPrivateData past `HEAD` exceeds `MAX_PART` (1 MiB),
/// `header_from_file` returns `None` so callers fall back to reading the whole
/// file, rather than returning `Some` with `camera_look: None`.
#[test]
fn partial_header_over_one_mib_cap_returns_none_instead_of_dropping_camera_look() {
    use crate::container::test_tiff::{offsets, point};

    let mut fuji_note = b"FUJIFILM".to_vec();
    fuji_note.extend(12u32.to_le_bytes());
    fuji_note.extend(1u16.to_le_bytes());
    fuji_note.extend(0x1401u16.to_le_bytes());
    fuji_note.extend(3u16.to_le_bytes());
    fuji_note.extend(1u32.to_le_bytes());
    fuji_note.extend(0x0600u16.to_le_bytes());
    fuji_note.extend([0, 0]);
    let mut priv_data = b"Adobe\0MakN".to_vec();
    priv_data.extend((fuji_note.len() as u32 + 6).to_be_bytes());
    priv_data.extend(b"II\0\0\0\0");
    priv_data.extend(&fuji_note);
    priv_data.resize(MAX_PART as usize + 4096, 0);
    let pad1 = vec![0x55u8; 600_000];
    let raw_data = vec![0u8; 4 * 2 * 2];
    let tail_pad = vec![0x33u8; 100_000];
    let at = offsets(&[&pad1, &raw_data, &priv_data, &tail_pad]);
    let ifd0 = vec![
        long(LE, 254, &[0]),
        long(LE, 256, &[4]),
        long(LE, 257, &[2]),
        short(LE, 258, &[16]),
        short(LE, 259, &[1]),
        short(LE, 262, &[32803]),
        ascii_e(271, "FUJIFILM"),
        ascii_e(272, "X-T5"),
        long(LE, 273, &[at[1]]),
        long(LE, 279, &[raw_data.len() as u32]),
        short(LE, 33421, &[2, 2]),
        E(33422, 1, vec![0, 1, 1, 2]),
        E(50706, 1, vec![1, 4, 0, 0]),
        E(50740, 7, vec![0; priv_data.len()]),
    ];
    let mut file = tiff(
        b"II*\0",
        LE,
        ifd0,
        vec![],
        &[&pad1, &raw_data, &priv_data, &tail_pad],
    );
    point(&mut file, LE, 50740, priv_data.len(), at[2]);
    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.camera_look.as_deref(), Some("Classic Chrome"));
    assert!(header_from_file(&mut Cursor::new(&file)).is_none());
}

/// Regression test: an Olympus/OM ORF whose `0x927c` MakerNote blob exceeds
/// `MAX_PART` (1 MiB, because modern bodies enclose the embedded preview inside
/// the maker note) still reads in pieces and extracts `camera_look`.
#[test]
fn olympus_orf_with_over_one_mib_maker_note_reads_in_pieces_with_camera_look() {
    use crate::container::test_tiff::{offsets, point};

    // OLYMPUS\0II\x03\x00 + main IFD (1 entry: 0x2020 CameraSettings -> offset 32)
    // + CameraSettings IFD at offset 32 (1 entry: 0x0520 PictureMode = 256 Monochrome)
    // + 1.5 MiB embedded preview tail inside the 0x927c blob!
    let mut mn = Vec::new();
    mn.extend(b"OLYMPUS\0II\x03\x00");
    mn.extend(1u16.to_le_bytes()); // 1 entry in main IFD
    mn.extend(0x2020u16.to_le_bytes()); // CameraSettings
    mn.extend(4u16.to_le_bytes()); // LONG
    mn.extend(1u32.to_le_bytes());
    mn.extend(32u32.to_le_bytes()); // CameraSettings IFD at +32 within maker note
    mn.extend(0u32.to_le_bytes()); // next IFD = 0
    assert_eq!(mn.len(), 30);
    mn.resize(32, 0);
    mn.extend(1u16.to_le_bytes()); // 1 entry in CameraSettings
    mn.extend(0x0520u16.to_le_bytes()); // PictureMode
    mn.extend(3u16.to_le_bytes()); // SHORT
    mn.extend(2u32.to_le_bytes()); // count 2 (inline 4 bytes)
    mn.extend(256u16.to_le_bytes()); // Monochrome
    mn.extend(2u16.to_le_bytes());
    mn.extend(0u32.to_le_bytes());
    // Pad maker note past MAX_PART (1.5 MiB), simulating an embedded preview inside 0x927c.
    mn.resize(MAX_PART as usize + 512 * 1024, 0xaa);

    let strip = vec![0u8; 4 * 4 * 2];
    let tail_pad = vec![0x33u8; 100_000];
    let at = offsets(&[&strip, &mn, &tail_pad]);
    let ifd0 = vec![
        ascii_e(271, "OLYMPUS CORPORATION"),
        ascii_e(272, "E-M1MarkIII"),
        long(LE, 256, &[4]),
        long(LE, 257, &[4]),
        short(LE, 258, &[16]),
        short(LE, 259, &[1]),
        long(LE, 273, &[at[0]]),
        long(LE, 279, &[strip.len() as u32]),
    ];
    let exif = vec![E(0x927c, 7, vec![0; mn.len()])];
    let mut file = tiff(b"IIRO", LE, ifd0, exif, &[&strip, &mn, &tail_pad]);
    point(&mut file, LE, 0x927c, mn.len(), at[1]);

    let whole = crate::open(&file).unwrap();
    assert_eq!(whole.camera_look.as_deref(), Some("Monotone"));
    let partial = header_from_file(&mut Cursor::new(&file))
        .expect("ORF with >1 MiB maker note must still read in pieces");
    assert_eq!(partial.info.camera_look, whole.camera_look);
}

/// Regression test: a DNG from a make whose `DNGPrivateData` `dng::open` does
/// not read (e.g. Microsoft Lumia) still reads in pieces when `DNGPrivateData`
/// exceeds `MAX_PART` (1 MiB).
#[test]
fn non_vendor_dng_with_over_one_mib_private_data_still_reads_in_pieces() {
    use crate::container::test_tiff::{offsets, point};

    let priv_data = vec![0x77u8; MAX_PART as usize + 512 * 1024];
    let pad1 = vec![0x55u8; 600_000];
    let raw_data = vec![0u8; 4 * 2 * 2];
    let tail_pad = vec![0x33u8; 100_000];
    let at = offsets(&[&pad1, &raw_data, &priv_data, &tail_pad]);
    let ifd0 = vec![
        long(LE, 254, &[0]),
        long(LE, 256, &[4]),
        long(LE, 257, &[2]),
        short(LE, 258, &[16]),
        short(LE, 259, &[1]),
        short(LE, 262, &[32803]),
        ascii_e(271, "Microsoft"),
        ascii_e(272, "Lumia 950 XL"),
        long(LE, 273, &[at[1]]),
        long(LE, 279, &[raw_data.len() as u32]),
        short(LE, 33421, &[2, 2]),
        E(33422, 1, vec![0, 1, 1, 2]),
        E(50706, 1, vec![1, 4, 0, 0]),
        E(50740, 7, vec![0; priv_data.len()]),
    ];
    let mut file = tiff(
        b"II*\0",
        LE,
        ifd0,
        vec![],
        &[&pad1, &raw_data, &priv_data, &tail_pad],
    );
    point(&mut file, LE, 50740, priv_data.len(), at[2]);

    let whole = crate::open(&file).unwrap();
    let partial = header_from_file(&mut Cursor::new(&file))
        .expect("non-vendor DNG with >1 MiB DNGPrivateData must still read in pieces");
    assert_eq!(partial.info.camera_look, whole.camera_look);
}

/// A file of `len` zero bytes that holds none of them.
struct Zeros {
    len: u64,
    at: u64,
}

impl std::io::Read for Zeros {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = usize::try_from(self.len.saturating_sub(self.at))
            .unwrap_or(usize::MAX)
            .min(buf.len());
        buf[..n].fill(0);
        self.at += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for Zeros {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.at = match pos {
            std::io::SeekFrom::Start(at) => at,
            std::io::SeekFrom::End(by) => self.len.saturating_add_signed(by),
            std::io::SeekFrom::Current(by) => self.at.saturating_add_signed(by),
        };
        Ok(self.at)
    }
}

/// The memory this process keeps resident, in bytes: Linux's `VmRSS`, the
/// RSS `ps` reports on macOS. `None` elsewhere, or when it can't be read.
fn resident() -> Option<u64> {
    let kib = if cfg!(target_os = "linux") {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        line.split_whitespace().nth(1)?.parse::<u64>().ok()?
    } else if cfg!(target_os = "macos") {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()?;
        String::from_utf8(out.stdout)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?
    } else {
        return None;
    };
    Some(kib << 10)
}

/// Measured in a child process of its own, which runs this test alone: the
/// memory other tests take while they run beside it is resident too.
#[test]
fn the_parts_of_a_file_not_read_take_no_memory() {
    const CHILD: &str = "RAWMAKASE_SPARSE_MEMORY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // libtest names a test by its path without the crate name.
        let (_crate, module) = module_path!().split_once("::").unwrap();
        let name = format!("{module}::the_parts_of_a_file_not_read_take_no_memory");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        // libtest exits 0 when `--exact` matches nothing, so a stale name would
        // pass without checking anything. Require that the child ran the test.
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains(" 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    const LEN: u64 = 256 << 20;
    let Some(before) = resident() else {
        return;
    };
    let read = |f: &mut Sparse<Zeros>| {
        f.fill(0, HEAD).unwrap();
        f.fill(LEN - TAIL, TAIL).unwrap();
    };
    // One file's header read and let go, then the next's: an allocator that
    // hands the first buffer back for the second zeroes it by writing
    // (macOS's does), which keeps all of it resident.
    let mut first = Sparse::new(Zeros { len: LEN, at: 0 }).unwrap();
    read(&mut first);
    drop(first);
    let mut next = Sparse::new(Zeros { len: LEN, at: 0 }).unwrap();
    read(&mut next);
    let grew = resident().unwrap().saturating_sub(before);
    assert!(
        grew < LEN / 4,
        "two {} MiB files' starts and ends read in pieces kept {} MiB more resident",
        LEN >> 20,
        grew >> 20
    );
}
