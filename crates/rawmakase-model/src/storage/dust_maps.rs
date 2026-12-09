//! Sparse AI film dust detections stored as a content-addressed [`Bitmap`]
//! (`channels = 4, depth = 2`, 8 bytes per cell, two cells = 16 bytes per record):
//!
//! - Record 0 (header): `[MAGIC = b"RMD1", count: u32, frame_width: u32, frame_height: u32]`
//! - Records `1..=count`: `[pixel_index: u32, confidence: f32, contrast: f32, reserved: 0u32]`
//! - Trailing cells in the last row (when `count + 1 > 512`): all zero.
//!
//! Storing only pixels above the candidate floor (typically <0.5% of a scan) keeps
//! a 16–50 MP scan's dust map under a few hundred kilobytes, works at any scan
//! resolution without hitting bitmap side limits, and lets the engine re-threshold
//! and contrast-filter at any Sensitivity in milliseconds without ONNX.
use super::bitmaps::Bitmap;
use super::mask_assets::{Kind, validate_kind};
use anyhow::{Result, ensure};

/// Magic bytes (`RMD1`) identifying a version-1 sparse dust map header.
const MAGIC: u32 = u32::from_le_bytes(*b"RMD1");
/// Maximum frame pixels supported (matches scanner limit).
pub const MAX_FRAME_PIXELS: u64 = 150_000_000;
/// Maximum candidate entries per dust map (~24 MiB uncompressed limit).
pub const MAX_CANDIDATES: usize = 1_500_000;
/// Number of 8-byte cells per row when a map spans multiple rows (512 records/row).
const ROW_CELLS: usize = 1024;

/// One candidate dust pixel in a sparse [`DustMap`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DustCandidate {
    /// Row-major pixel index `y * width + x` in the upright scan.
    pub index: u32,
    /// Network confidence in `0.0..=1.0`.
    pub confidence: f32,
    /// Local grain contrast `(background - x) / grain`.
    pub contrast: f32,
}

/// Decoded sparse dust detection map for a `width` × `height` frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DustMap {
    pub width: u32,
    pub height: u32,
    /// Candidate pixels in strictly increasing [`DustCandidate::index`] order.
    pub candidates: Vec<DustCandidate>,
}

/// The pixels of a `width` × `height` frame, when a dust map can be kept for it:
/// not empty and at most [`MAX_FRAME_PIXELS`]. Detection asks before it runs the
/// model, so a frame [`encode`] would refuse costs no inference.
pub fn frame_pixels(width: u32, height: u32) -> Result<u64> {
    (width as u64)
        .checked_mul(height as u64)
        .filter(|&n| n > 0 && n <= MAX_FRAME_PIXELS && n <= u32::MAX as u64)
        .ok_or_else(|| anyhow::anyhow!("A dust map's frame size {width}×{height} is invalid"))
}

/// Encodes `map` into a canonical `Kind::DustMap` [`Bitmap`].
pub fn encode(map: &DustMap) -> Result<Bitmap> {
    let frame_pixels = frame_pixels(map.width, map.height)?;
    ensure!(
        map.candidates.len() <= MAX_CANDIDATES,
        "A dust map has too many candidates ({})",
        map.candidates.len()
    );
    let mut prev: Option<u32> = None;
    for c in &map.candidates {
        ensure!(
            u64::from(c.index) < frame_pixels,
            "A dust candidate lies outside its frame"
        );
        if let Some(p) = prev {
            ensure!(
                c.index > p,
                "Dust candidates must be in strictly increasing pixel order"
            );
        }
        prev = Some(c.index);
        ensure!(
            c.confidence.is_finite() && (0. ..=1.).contains(&c.confidence),
            "A dust candidate holds an invalid confidence"
        );
        ensure!(
            c.contrast.is_finite(),
            "A dust candidate holds a non-finite contrast"
        );
    }

    let records = 1 + map.candidates.len();
    let cells = records * 2;
    let (bw, bh) = if cells <= ROW_CELLS {
        (cells as u32, 1u32)
    } else {
        (ROW_CELLS as u32, cells.div_ceil(ROW_CELLS) as u32)
    };
    let byte_len = bw as usize * bh as usize * 8;
    let mut data = vec![0u8; byte_len];
    let write_record = |buf: &mut [u8], rec: usize, a: u32, b: u32, c: u32, d: u32| {
        let off = rec * 16;
        buf[off..off + 4].copy_from_slice(&a.to_le_bytes());
        buf[off + 4..off + 8].copy_from_slice(&b.to_le_bytes());
        buf[off + 8..off + 12].copy_from_slice(&c.to_le_bytes());
        buf[off + 12..off + 16].copy_from_slice(&d.to_le_bytes());
    };
    write_record(
        &mut data,
        0,
        MAGIC,
        map.candidates.len() as u32,
        map.width,
        map.height,
    );
    for (i, cand) in map.candidates.iter().enumerate() {
        write_record(
            &mut data,
            i + 1,
            cand.index,
            cand.confidence.to_bits(),
            cand.contrast.to_bits(),
            0,
        );
    }
    let bitmap = Bitmap {
        width: bw,
        height: bh,
        channels: 4,
        depth: 2,
        data,
    };
    validate_kind(&bitmap, Kind::DustMap)?;
    Ok(bitmap)
}

/// Validates and decodes a `Kind::DustMap` [`Bitmap`].
pub fn decode(bitmap: &Bitmap) -> Result<DustMap> {
    validate_kind(bitmap, Kind::DustMap)?;
    ensure!(
        bitmap.data.len() >= 16 && bitmap.data.len().is_multiple_of(16),
        "A dust map's size is not whole records"
    );
    let u32_at = |off: usize| u32::from_le_bytes(bitmap.data[off..off + 4].try_into().unwrap());
    let magic = u32_at(0);
    ensure!(magic == MAGIC, "Not a v1 dust map");
    let count = u32_at(4) as usize;
    let width = u32_at(8);
    let height = u32_at(12);
    let frame_pixels = (width as u64)
        .checked_mul(height as u64)
        .filter(|&n| n > 0 && n <= MAX_FRAME_PIXELS && n <= u32::MAX as u64)
        .ok_or_else(|| anyhow::anyhow!("A dust map's frame size {width}×{height} is invalid"))?;
    ensure!(
        count <= MAX_CANDIDATES,
        "A dust map holds too many candidates"
    );
    let total_records = bitmap.data.len() / 16;
    ensure!(
        count < total_records,
        "A dust map's candidate count exceeds its stored bytes"
    );
    let mut candidates = Vec::with_capacity(count);
    let mut prev: Option<u32> = None;
    for i in 0..count {
        let off = (i + 1) * 16;
        let index = u32_at(off);
        let confidence = f32::from_bits(u32_at(off + 4));
        let contrast = f32::from_bits(u32_at(off + 8));
        let reserved = u32_at(off + 12);
        ensure!(reserved == 0, "A dust map holds unknown candidate flags");
        ensure!(
            u64::from(index) < frame_pixels,
            "A dust candidate lies outside its frame"
        );
        if let Some(p) = prev {
            ensure!(index > p, "Dust candidates are out of order");
        }
        prev = Some(index);
        ensure!(
            confidence.is_finite() && (0. ..=1.).contains(&confidence),
            "A dust candidate holds an invalid confidence"
        );
        ensure!(
            contrast.is_finite(),
            "A dust candidate holds a non-finite contrast"
        );
        candidates.push(DustCandidate {
            index,
            confidence,
            contrast,
        });
    }
    let trailing_start = (1 + count) * 16;
    ensure!(
        bitmap.data[trailing_start..].iter().all(|&b| b == 0),
        "A dust map has non-zero padding"
    );
    Ok(DustMap {
        width,
        height,
        candidates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_dust_map_round_trips_and_validates() {
        let map = DustMap {
            width: 4968,
            height: 3336,
            candidates: vec![
                DustCandidate {
                    index: 12,
                    confidence: 0.5,
                    contrast: 4.0,
                },
                DustCandidate {
                    index: 10_000_000,
                    confidence: 0.99,
                    contrast: 12.25,
                },
            ],
        };
        let bmp = encode(&map).unwrap();
        assert_eq!((bmp.channels, bmp.depth), (4, 2));
        let back = decode(&bmp).unwrap();
        assert_eq!(back, map);

        // Multi-row packing (>512 records).
        let big = DustMap {
            width: 2000,
            height: 1500,
            candidates: (0..1200u32)
                .map(|i| DustCandidate {
                    index: i * 10,
                    confidence: 0.6,
                    contrast: 5.0,
                })
                .collect(),
        };
        let bmp_big = encode(&big).unwrap();
        assert!(bmp_big.height > 1);
        assert_eq!(decode(&bmp_big).unwrap(), big);

        // Rejects unsorted and out-of-bounds candidates.
        let mut bad = map.clone();
        bad.candidates.reverse();
        assert!(encode(&bad).is_err());
        let mut oob = map;
        oob.candidates[0].index = 4968 * 3336;
        assert!(encode(&oob).is_err());
    }
}
