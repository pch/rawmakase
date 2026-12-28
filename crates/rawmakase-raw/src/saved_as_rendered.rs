//! RAWs saved under a rendered file's name: the TIFFs of the EOS-1D and 1Ds,
//! Kodak's DCS backs and bodies, Phase One's and Leaf's backs, a DNG named
//! as a TIFF, and a Raspberry Pi's JPEG with Broadcom's raw block after it
//! ([`is_raspberry_pi_raw`]). Most TIFFs are rendered files, and an export
//! names its camera in its EXIF too, so a TIFF is asked in two steps:
//! [`may_be_raw_tiff`] looks with a few small reads for what each of those
//! containers has and a rendered TIFF almost never does, and only a file
//! that has it is opened whole ([`crate::open`]), which settles it. A
//! container that is saved as a TIFF owes a mark here and a place in
//! [`saved_as_tiff`]: [`crate::open`] checks, in debug builds, that every file
//! it opens as one of those is marked.
use crate::container::tiff::NAME_MAX;
use crate::container::{cr2, dcs, mos};
use rawmakase_tiff::{Entry, Tiff, kind};
use std::io::{Read, Seek};

/// Whether the TIFF `file` has a mark of a RAW saved as a TIFF, as the
/// decoders recognise each: Phase One's signature after the TIFF header and
/// the directory it points to, a DNG's version, Kodak's private directory,
/// Leaf's packets, an older DCS's response curve under Kodak's make, or
/// Canon's make with a maker note that says where its raw data is. Reads the
/// header and the first directory, Phase One's directory count, and for a
/// file that names Canon its EXIF directory and maker note; nothing else.
/// `true` says only that the RAW decoders should be asked; `false` for a file
/// that can't be read or isn't a TIFF.
pub fn may_be_raw_tiff(file: impl Read + Seek) -> bool {
    marked(file).unwrap_or(false)
}

fn marked(file: impl Read + Seek) -> Option<bool> {
    let mut t = Tiff::open(file, 0)?;
    if phase_one(&mut t).is_some() {
        return Some(true);
    }
    let ifd0 = t.ifd(t.first)?;
    if [DNG_VERSION, dcs::KODAK_IFD, mos::LEAF_DATA]
        .iter()
        .any(|tag| ifd0.contains_key(tag))
    {
        return Some(true);
    }
    let mut make = |max| ifd0.get(&271).and_then(|e| text_upto(&mut t, e, max));
    if make(dcs::EIGHT_BIT_MAKE_MAX).is_some_and(|m| m.trim().eq_ignore_ascii_case("KODAK"))
        && ifd0.contains_key(&dcs::GRAY_RESPONSE_CURVE)
    {
        return Some(true);
    }
    if !make(NAME_MAX).is_some_and(|m| m.starts_with("Canon")) {
        return Some(false);
    }
    let exif = t.ifd(t.offset(ifd0.get(&34665)?)?)?;
    // The maker note is of type UNDEFINED: its value is where it is.
    let note = u64::from(t.u32(&exif.get(&37500)?.value));
    Some(t.ifd(note)?.contains_key(&cr2::RAW_DATA_OFFSET))
}

/// A DNG's DNGVersion, in IFD0.
const DNG_VERSION: u16 = 50706;

/// Whether Phase One's directory block follows the TIFF header, as its reader
/// first finds it (`vendor::phase_one::read`): "IIII" or "MMMM" at byte 8,
/// and at the offset it gives a directory of 1 to its most entries. Four
/// bytes of a rendered TIFF's first strip can read as the signature; its
/// directory, almost never.
fn phase_one<R: Read + Seek>(t: &mut Tiff<R>) -> Option<()> {
    let block = t.bytes(8, 12)?;
    let little = match &block[..4] {
        b"IIII" => true,
        b"MMMM" => false,
        _ => return None,
    };
    let u32_of = |b: &[u8]| {
        let b = [b[0], b[1], b[2], b[3]];
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let at = 8 + u64::from(u32_of(&block[8..12]));
    let count = u32_of(&t.bytes(at, 4)?);
    (1..=crate::vendor::phase_one::MAX_ENTRIES)
        .contains(&count)
        .then_some(())
}

/// Whether `info` is of a container some cameras save as a TIFF, which
/// [`may_be_raw_tiff`] has a mark of: by its plan, so a new variant of one of
/// these containers is covered; a new container saved as a TIFF must be added
/// here, with its mark.
pub(crate) fn saved_as_tiff(info: &crate::info::RawInfo) -> bool {
    use crate::variant::{Plan, Variant};
    matches!(
        info.plan,
        Plan::Dng(_) | Plan::Iiq(_) | Plan::Mos(_) | Plan::Dcs(_)
    ) || info.variant == Variant::CanonTif
}

/// The text of the ASCII (or BYTE, or UNDEFINED) entry `e`, as the decoders read a
/// name (`TiffFile::text_upto`): its first `max` bytes, up to the first NUL.
fn text_upto<R: Read + Seek>(t: &mut Tiff<R>, e: &Entry, max: usize) -> Option<String> {
    if !matches!(e.kind, kind::ASCII | kind::BYTE | kind::UNDEFINED) {
        return None;
    }
    let len = (e.count as usize).min(max);
    let raw = if len <= 4 {
        e.value[..len].to_vec()
    } else {
        t.bytes(u64::from(t.u32(&e.value)), len)?
    };
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    Some(String::from_utf8_lossy(&raw[..end]).into_owned())
}

/// Whether `file` is a Raspberry Pi's RAW: a JPEG followed by Broadcom's raw
/// block. Reads a JPEG whole, to find where it ends, and any other file's
/// first two bytes.
pub fn is_raspberry_pi_raw(file: &mut impl Read) -> std::io::Result<bool> {
    let mut bytes = Vec::new();
    file.by_ref().take(2).read_to_end(&mut bytes)?;
    if bytes != [0xff, 0xd8] {
        return Ok(false);
    }
    file.read_to_end(&mut bytes)?;
    Ok(crate::container::brcm::is_brcm(&bytes))
}

/// RAWs saved under a rendered file's name, for tests here and in other
/// crates.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    /// An older Kodak DCS's RAW, a big-endian TIFF of 1024 × 2 8-bit codes.
    pub fn kodak_dcs_tiff() -> Vec<u8> {
        let codes: Vec<u8> = (0..2048).map(|i| (i % 256) as u8).collect();
        crate::container::dcs::eight_bit_test_file(&codes)
    }

    /// A rendered TIFF that has an older DCS's mark (Kodak's make and a response
    /// curve) though it is no RAW: 2 × 1 pixels of 8-bit RGB.
    pub fn marked_rendered_tiff() -> Vec<u8> {
        use crate::container::test_tiff::{E, ascii, long, short, shorts, tiff};
        use crate::io::Order;
        let le = Order::Little;
        let pixels = [200u8, 100, 50, 10, 20, 30];
        let curve: Vec<u16> = (0..256).collect();
        let ifd0 = vec![
            long(le, 256, &[2]),
            long(le, 257, &[1]),
            short(le, 258, &[8, 8, 8]),
            short(le, 259, &[1]),
            short(le, 262, &[2]),
            ascii(271, "KODAK"),
            long(le, 273, &[8]),
            short(le, 277, &[3]),
            long(le, 278, &[1]),
            long(le, 279, &[pixels.len() as u32]),
            E(
                crate::container::dcs::GRAY_RESPONSE_CURVE,
                3,
                shorts(le, &curve),
            ),
        ];
        tiff(b"II*\0", le, ifd0, vec![], &[&pixels])
    }

    /// A Raspberry Pi's RAW: an empty JPEG, then Broadcom's raw block of an
    /// IMX219 of 8 × 2.
    pub fn raspberry_pi_jpeg() -> Vec<u8> {
        raspberry_pi_after(&[0xff, 0xd8, 0xff, 0xd9])
    }

    /// A Raspberry Pi's RAW whose JPEG is `jpeg`: Broadcom's raw block of an
    /// IMX219 of 8 × 2 after it.
    pub fn raspberry_pi_after(jpeg: &[u8]) -> Vec<u8> {
        crate::container::brcm::test_file(jpeg, "imx219 version 1.0", 10)
    }
}

#[cfg(test)]
mod tests {
    use super::may_be_raw_tiff;
    use crate::container::test_tiff::{ascii, long, short, tiff};
    use crate::io::Order;
    use std::io::Cursor;

    fn marked(bytes: &[u8]) -> bool {
        may_be_raw_tiff(Cursor::new(bytes))
    }

    /// Each RAW saved as a TIFF is marked, and is what the decoders open.
    #[test]
    fn a_raw_saved_as_a_tiff_is_marked() {
        let samples: Vec<u16> = (0..8).map(|v| v * 100).collect();
        let jpeg = crate::codec::ljpeg::tests::encode(&samples, 4, 12, 1);
        let words: Vec<u8> = (0..16u16).flat_map(|v| v.to_be_bytes()).collect();
        for (name, file) in [
            ("Canon TIF", crate::container::cr2::tests::canon_tif().0),
            ("DCS", crate::container::dcs::tests::dcs(&jpeg)),
            ("older DCS", super::test_support::kodak_dcs_tiff()),
            (
                "Phase One",
                crate::container::iiq::tests::iiq("P30", 8, [[1, 2, 3, 4], [5, 6, 7, 8]]),
            ),
            ("Leaf", crate::container::mos::tests::mos(1, &words, 1)),
            (
                "DNG",
                std::fs::read(format!(
                    "{}/../../tests/corpus/charts/synthetic-d65.dng",
                    std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
                ))
                .unwrap(),
            ),
        ] {
            assert!(marked(&file), "{name}");
            assert!(crate::open(&file).is_ok(), "{name}");
        }
        // An older DCS whose make ends at a NUL before its padding: the
        // decoders read the make up to the NUL, and so does the mark.
        let mut padded = super::test_support::kodak_dcs_tiff();
        let at = padded
            .windows(16)
            .position(|w| w == b"KODAK           ")
            .unwrap();
        padded[at + 5] = 0;
        assert!(crate::open(&padded).is_ok());
        assert!(marked(&padded));
    }

    /// A rendered TIFF is not marked: one that names its camera, as an export
    /// does (Canon's without a maker note saying where raw data is, Kodak's
    /// without its curve), and a file that isn't a TIFF.
    #[test]
    fn a_rendered_tiff_is_not_marked() {
        let le = Order::Little;
        let rgb = |more: Vec<_>| {
            let mut ifd0 = vec![
                long(le, 256, &[4]),
                long(le, 257, &[2]),
                short(le, 258, &[16, 16, 16]),
                short(le, 277, &[3]),
            ];
            ifd0.extend(more);
            tiff(b"II*\0", le, ifd0, vec![], &[])
        };
        for more in [
            vec![ascii(271, "Canon"), ascii(272, "Canon EOS-1D")],
            vec![ascii(271, "KODAK"), ascii(272, "DCS460D")],
            vec![ascii(271, "NIKON CORPORATION"), ascii(272, "NIKON Z 8")],
            vec![],
        ] {
            assert!(!marked(&rgb(more)));
        }
        // A grey TIFF whose first strip, just after the header, reads as
        // Phase One's signature: it has no directory where one would follow.
        for grey in *b"IM" {
            let strip = [grey; 16];
            let ifd0 = vec![
                long(le, 256, &[4]),
                long(le, 257, &[4]),
                short(le, 258, &[8]),
                short(le, 262, &[1]),
                long(le, 273, &[8]),
                long(le, 279, &[16]),
            ];
            assert!(!marked(&tiff(b"II*\0", le, ifd0, vec![], &[&strip])));
        }
        assert!(!marked(&super::test_support::raspberry_pi_jpeg()));
        // Marked, though no RAW: the decoders, asked, say so.
        let marked_rendered = super::test_support::marked_rendered_tiff();
        assert!(marked(&marked_rendered));
        assert!(crate::open(&marked_rendered).is_err());
    }

    /// A Raspberry Pi's RAW is a JPEG with Broadcom's block after it; a JPEG
    /// without one, and a file that isn't a JPEG, are not.
    #[test]
    fn a_raspberry_pi_raw_is_a_jpeg_with_a_raw_block() {
        let pi = |bytes: &[u8]| super::is_raspberry_pi_raw(&mut Cursor::new(bytes)).unwrap();
        let raw = super::test_support::raspberry_pi_jpeg();
        assert!(pi(&raw));
        assert!(crate::open(&raw).is_ok());
        assert!(!pi(&[0xff, 0xd8, 0xff, 0xd9]));
        assert!(!pi(&raw[2..]));
        assert!(!pi(b""));
        assert!(!marked(b"not a tiff"));
        assert!(!marked(b""));
    }
}
