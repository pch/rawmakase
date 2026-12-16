//! One AV1 still decoded through `heifer-av1-dec` (pure Rust, `#![forbid(unsafe_code)]`).

use anyhow::{Result, bail};
use heifer_av1_dec::{Decoder, NativePicture, ObuType, SamplePlanes};

/// The largest frame the decoder allocates, as many pixels as `prepare` lets
/// a file have: a bitstream that claims more than its container is refused
/// before its planes are allocated.
const MAX_PIXELS: u32 = 150_000_000;
const MAX_FRAME_OBUS: usize = 64;
const MAX_OBUS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Layout {
    I400,
    I420,
    I422,
    I444,
}

/// A decoded picture with its native-width planes and CICP colour metadata.
pub(super) struct Picture {
    picture: NativePicture,
    matrix: u8,
    full_range: bool,
}

impl Picture {
    pub(super) fn width(&self) -> u32 {
        self.picture.width
    }

    pub(super) fn height(&self) -> u32 {
        self.picture.height
    }

    pub(super) fn depth(&self) -> u8 {
        self.picture.bit_depth
    }

    pub(super) fn layout(&self) -> Layout {
        let plane_count = match &self.picture.planes {
            SamplePlanes::U8(p) => p.len(),
            SamplePlanes::U16(p) => p.len(),
        };
        match (
            plane_count,
            self.picture.subsampling_x,
            self.picture.subsampling_y,
        ) {
            (1, _, _) => Layout::I400,
            (_, true, true) => Layout::I420,
            (_, true, false) => Layout::I422,
            _ => Layout::I444,
        }
    }

    fn plane_stride(&self, i: usize) -> usize {
        if i == 0 || !self.picture.subsampling_x {
            self.picture.width as usize
        } else {
            (self.picture.width as usize).div_ceil(2)
        }
    }

    /// 8-bit plane `i` (Y, U, V) and its stride in bytes; empty for 10/12-bit
    /// pictures or the chroma planes of a monochrome picture.
    pub(super) fn plane(&self, i: usize) -> (&[u8], usize) {
        match &self.picture.planes {
            SamplePlanes::U8(planes) => planes
                .get(i)
                .map_or((&[], 0), |p| (p.as_slice(), self.plane_stride(i))),
            SamplePlanes::U16(_) => (&[], 0),
        }
    }

    /// 10- or 12-bit plane `i` (Y, U, V) and its stride in samples; empty for
    /// 8-bit pictures or the chroma planes of a monochrome picture.
    pub(super) fn plane16(&self, i: usize) -> (&[u16], u32) {
        match &self.picture.planes {
            SamplePlanes::U16(planes) => planes
                .get(i)
                .map_or((&[], 0), |p| (p.as_slice(), self.plane_stride(i) as u32)),
            SamplePlanes::U8(_) => (&[], 0),
        }
    }

    /// CICP matrix coefficients from the sequence header; unspecified (2)
    /// without one.
    pub(super) fn matrix(&self) -> u8 {
        self.matrix
    }

    pub(super) fn full_range(&self) -> bool {
        self.full_range
    }
}

/// The first picture of the AV1 bitstream `obu`.
pub(super) fn decode(obu: &[u8]) -> Result<Picture> {
    if obu.is_empty() {
        bail!("The AV1 data is empty");
    }
    let mut frame_obus = 0usize;
    let mut total_obus = 0usize;
    for item in heifer_av1_dec::obus(obu) {
        let o = item.map_err(|e| anyhow::anyhow!("The AV1 data can't be decoded: {e}"))?;
        total_obus += 1;
        if total_obus > MAX_OBUS {
            bail!("The AV1 data has too many OBUs");
        }
        if matches!(o.obu_type, ObuType::Frame | ObuType::FrameHeader) {
            frame_obus += 1;
            if frame_obus > MAX_FRAME_OBUS {
                bail!("The AV1 data has too many frames");
            }
        }
    }
    let coded_frames = heifer_av1_dec::frames(obu, &[])
        .map_err(|e| anyhow::anyhow!("The AV1 data can't be decoded: {e}"))?;
    let mut decoder = Decoder::new().with_max_pixels(u64::from(MAX_PIXELS));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        decoder = decoder.with_threads(threads);
    }
    for frame in &coded_frames {
        if let Some(picture) = decoder
            .decode_native(frame)
            .map_err(|e| anyhow::anyhow!("The AV1 data can't be decoded: {e}"))?
        {
            return Ok(Picture {
                picture,
                matrix: frame.sequence.color.matrix_coefficients,
                full_range: frame.sequence.color.full_range,
            });
        }
    }
    bail!("The AV1 data is incomplete")
}

#[cfg(test)]
mod tests {
    /// The AV1 data of the primary item of the fixture `name`.
    fn obu(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/data/formats")
            .join(name);
        let mut file = std::fs::File::open(path).unwrap();
        let heif = rawmakase_interop::isobmff::Heif::read(&mut file).unwrap();
        heif.data(&mut file, heif.primary).unwrap()
    }

    #[test]
    fn an_av1_still_decodes_at_its_size_and_depth() {
        let picture = super::decode(&obu("ten-bit.avif")).unwrap();
        assert_eq!((picture.width(), picture.height()), (16, 12));
        assert_eq!(picture.depth(), 10);
        let (y, stride) = picture.plane16(0);
        assert!(stride >= 16 && y.len() >= stride as usize * 12);
    }

    #[test]
    fn cut_off_av1_data_is_an_error_not_a_hang() {
        let obu = obu("ten-bit.avif");
        for keep in [obu.len() - 1, obu.len() / 2, 3, 0] {
            assert!(super::decode(&obu[..keep]).is_err(), "{keep}");
        }
        assert!(super::decode(&[0xff; 64]).is_err());
    }

    #[test]
    fn too_many_frame_obus_is_an_error() {
        // Minimal OBU_FRAME_HEADER (type 3, has_size=1, size=0): [0x1a, 0x00].
        let mut payload = Vec::with_capacity((super::MAX_FRAME_OBUS + 1) * 2);
        for _ in 0..=super::MAX_FRAME_OBUS {
            payload.extend_from_slice(&[0x1a, 0x00]);
        }
        let err = super::decode(&payload).err().expect("too many frames");
        assert!(err.to_string().contains("too many frames"), "{err}");

        // Minimal OBU_TEMPORAL_DELIMITER (type 2, has_size=1, size=0): [0x12, 0x00].
        let mut many_obus = Vec::with_capacity((super::MAX_OBUS + 1) * 2);
        for _ in 0..=super::MAX_OBUS {
            many_obus.extend_from_slice(&[0x12, 0x00]);
        }
        let err = super::decode(&many_obus).err().expect("too many OBUs");
        assert!(err.to_string().contains("too many OBUs"), "{err}");
    }
}
