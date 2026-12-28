//! A HEIF item's HEVC configuration (`hvcC`), read from the header: the depth
//! and chroma the system's decoder will give, and the size each sequence
//! parameter set (SPS) codes the picture at, there or in the item's data, so
//! a picture coded larger than RAWmakase opens is refused before the system's
//! decoder allocates it.

/// The largest `hvcC` read: its parameter sets take a few hundred bytes, and
/// an encoder's SEI banner a kilobyte or two.
const MAX_CONFIG: usize = 16 << 10;

/// Color description parsed from an SPS's VUI (`vui_parameters`, H.265 E.2.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Vui {
    /// `colour_primaries` when `colour_description_present_flag` is set.
    pub(super) primaries: Option<u8>,
    /// `transfer_characteristics` when `colour_description_present_flag` is set.
    pub(super) transfer: Option<u8>,
    /// `matrix_coeffs` when `colour_description_present_flag` is set; when absent
    /// (or unspecified, 2), MIAF defaults to BT.601 (6).
    pub(super) matrix: Option<u8>,
    /// `video_full_range_flag` when `video_signal_type_present_flag` is set.
    pub(super) full_range: Option<bool>,
}

/// What an `hvcC` (ISO/IEC 14496-15 HEVCDecoderConfigurationRecord) says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Config {
    /// Bits per luma sample.
    pub(super) depth: u8,
    /// `chroma_format_idc`: 0 monochrome, 1 4:2:0, 2 4:2:2, 3 4:4:4.
    pub(super) chroma: u8,
    /// Bytes before each NAL unit of the item's data giving its length: 1, 2
    /// or 4.
    pub(super) length_size: u8,
    /// The size each of its SPS codes the picture at.
    pub(super) coded: Vec<(u32, u32)>,
    /// The VUI color description shared by every SPS in `hvcC`, or `None` when
    /// there is no SPS, any SPS's VUI couldn't be parsed, or SPSs disagree.
    pub(super) vui: Option<Vui>,
}

impl Config {
    /// The record in `hvcc`; `None` when it is cut off, not version 1, over
    /// 16 KiB, or holds an SPS whose size can't be read.
    pub(super) fn read(hvcc: &[u8]) -> Option<Self> {
        if hvcc.len() < 23 || hvcc.len() > MAX_CONFIG || hvcc[0] != 1 {
            return None;
        }
        let length_size = (hvcc[21] & 3) + 1;
        if length_size == 3 {
            return None;
        }
        let mut rest = &hvcc[23..];
        let mut take = |n: usize| {
            let (head, tail) = rest.split_at_checked(n)?;
            rest = tail;
            Some(head)
        };
        let mut coded = Vec::new();
        let mut vui: Option<Vui> = None;
        let mut vui_ok = true;
        for _ in 0..hvcc[22] {
            take(1)?; // completeness and NAL unit type
            let count = u16::from_be_bytes(take(2)?.try_into().ok()?);
            for _ in 0..count {
                let len = u16::from_be_bytes(take(2)?.try_into().ok()?);
                if let Some(info) = sps_info(take(len as usize)?)? {
                    coded.push(info.size);
                    match (vui, info.vui) {
                        (_, None) => vui_ok = false,
                        (None, Some(v)) => vui = Some(v),
                        (Some(prev), Some(v)) if prev != v => vui_ok = false,
                        _ => {}
                    }
                }
            }
        }
        Some(Self {
            depth: (hvcc[17] & 7) + 8,
            chroma: hvcc[16] & 3,
            length_size,
            coded,
            vui: vui_ok.then_some(vui).flatten(),
        })
    }
}

/// The pixels in a picture coded at `size`.
pub(super) fn area((width, height): (u32, u32)) -> u128 {
    u128::from(width) * u128::from(height)
}

/// The largest [`area`] any SPS among an item's NAL units codes the picture
/// at, 0 with none, each unit after `length_size` bytes giving its length;
/// `None` when a unit is cut off, an SPS can't be read, or `expected_vui` is set
/// and an in-band SPS carries a missing or differing VUI (preventing an in-band
/// SPS from overriding `hvcC` on decoders that honor it). Only the largest is
/// kept, however many SPS there are.
pub(super) fn largest_coded_in(
    mut data: &[u8],
    length_size: u8,
    expected_vui: Option<Vui>,
) -> Option<u128> {
    let mut largest = 0;
    while !data.is_empty() {
        let (len, rest) = data.split_at_checked(usize::from(length_size))?;
        let len = len.iter().fold(0usize, |n, b| n << 8 | usize::from(*b));
        let (nal, rest) = rest.split_at_checked(len)?;
        if let Some(info) = sps_info(nal)? {
            if let Some(expected) = expected_vui
                && info.vui != Some(expected)
            {
                return None;
            }
            largest = largest.max(area(info.size));
        }
        data = rest;
    }
    Some(largest)
}

/// Parsed dimensions and optional VUI color description from one HEVC SPS.
struct SpsInfo {
    size: (u32, u32),
    vui: Option<Vui>,
}

/// The size and VUI color description an SPS NAL unit codes; `Some(None)` for a
/// NAL unit of another type, `None` for an SPS whose size can't be read. The VUI
/// is `None` when the SPS is truncated, malformed, or a non-base-layer SPS.
fn sps_info(nal: &[u8]) -> Option<Option<SpsInfo>> {
    // The two-byte NAL unit header: its type is bits 1 to 6; an SPS is 33.
    if (nal.first()? >> 1) & 0x3f != 33 {
        return Some(None);
    }
    let layer_id = ((nal[0] & 1) << 5) | (nal.get(1)? >> 3);
    parse_sps(&unescape(nal.get(2..)?), layer_id == 0).map(Some)
}

#[cfg(test)]
fn sps_size(nal: &[u8]) -> Option<Option<(u32, u32)>> {
    Ok::<_, ()>(sps_info(nal)?.map(|info| info.size)).ok()
}

/// A NAL unit's payload without its emulation prevention bytes: the 3 of
/// every 0, 0, 3.
fn unescape(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0;
    for &b in payload {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// The picture size and optional VUI color description a sequence parameter set's
/// RBSP codes (H.265 7.3.2.2.1 and Annex E E.2.1). Returns `None` if the SPS cannot
/// be read through `pic_width_in_luma_samples` / `pic_height_in_luma_samples`; if
/// anything past the coded size is truncated or out of range, the coded size is
/// still returned with `Vui` as `None`.
fn parse_sps(rbsp: &[u8], base_layer: bool) -> Option<SpsInfo> {
    let mut bits = Bits { data: rbsp, at: 0 };
    bits.skip(4)?; // sps_video_parameter_set_id
    let sub_layers = bits.read(3)? as usize;
    bits.skip(1)?; // sps_temporal_id_nesting_flag
    bits.skip(96)?; // the general profile, tier and level
    if sub_layers > 0 {
        let mut present = [(false, false); 7];
        for p in &mut present[..sub_layers] {
            *p = (bits.read(1)? == 1, bits.read(1)? == 1);
        }
        bits.skip(2 * (8 - sub_layers))?; // reserved_zero_2bits
        for (profile, level) in &present[..sub_layers] {
            bits.skip(if *profile { 88 } else { 0 } + if *level { 8 } else { 0 })?;
        }
    }
    bits.ue()?; // sps_seq_parameter_set_id
    let chroma = bits.ue()?;
    if chroma == 3 {
        bits.skip(1)?; // separate_colour_plane_flag
    }
    let size = (bits.ue()?, bits.ue()?);
    let vui = if base_layer && sub_layers <= 6 && chroma <= 3 {
        parse_sps_vui(&mut bits, sub_layers)
    } else {
        None
    };
    Some(SpsInfo { size, vui })
}

/// Reads the remainder of an SPS RBSP from `conformance_window_flag` through
/// `vui_parameters()`'s color description (H.265 7.3.2.2.1, E.2.1).
fn parse_sps_vui(bits: &mut Bits<'_>, sub_layers: usize) -> Option<Vui> {
    if bits.read(1)? == 1 {
        // conformance_window offsets
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    if bits.ue()? > 8 || bits.ue()? > 8 {
        // bit_depth_{luma,chroma}_minus8
        return None;
    }
    let max_poc_minus4 = bits.ue()?;
    if max_poc_minus4 > 12 {
        return None;
    }
    let max_poc_bits = (max_poc_minus4 + 4) as usize;
    let sub_layer_ordering = bits.read(1)? == 1;
    let start = if sub_layer_ordering { 0 } else { sub_layers };
    for _ in start..=sub_layers {
        bits.ue()?; // sps_max_dec_pic_buffering_minus1
        bits.ue()?; // sps_max_num_reorder_pics
        bits.ue()?; // sps_max_latency_increase_plus1
    }
    for _ in 0..6 {
        // coding/transform block sizes and hierarchy depths
        bits.ue()?;
    }
    if bits.read(1)? == 1 && bits.read(1)? == 1 {
        // scaling_list_enabled_flag && sps_scaling_list_data_present_flag
        skip_scaling_list_data(bits)?;
    }
    bits.skip(2)?; // amp_enabled_flag, sample_adaptive_offset_enabled_flag
    if bits.read(1)? == 1 {
        // pcm_enabled_flag
        bits.skip(8)?; // pcm_sample_bit_depth_{luma,chroma}_minus1
        bits.ue()?; // log2_min_pcm_luma_coding_block_size_minus3
        bits.ue()?; // log2_diff_max_min_pcm_luma_coding_block_size
        bits.skip(1)?; // pcm_loop_filter_disabled_flag
    }
    let num_rps = bits.ue()? as usize;
    if num_rps > 64 {
        return None;
    }
    // Track each RPS's derived DeltaPocS0 and DeltaPocS1 (H.265 §7.4.8 Eqs. 7-61/62/69)
    // so inter-predicted sets count only non-zero dPoc entries (and fail closed if any
    // entry yields dPoc == 0, where decoders can disagree).
    let mut rps_s0: Vec<Vec<i64>> = Vec::with_capacity(num_rps);
    let mut rps_s1: Vec<Vec<i64>> = Vec::with_capacity(num_rps);
    for i in 0..num_rps {
        let inter = i != 0 && bits.read(1)? == 1;
        if inter {
            let sign = bits.read(1)?;
            let abs_minus1 = bits.ue()?;
            if abs_minus1 > 32_767 {
                return None;
            }
            let delta_rps = (1 - 2 * i64::from(sign)) * (i64::from(abs_minus1) + 1);
            let prev_s0 = &rps_s0[i - 1];
            let prev_s1 = &rps_s1[i - 1];
            let prev_n = prev_s0.len() + prev_s1.len();
            let mut flags = [false; 65];
            for flag in &mut flags[..=prev_n] {
                let used = bits.read(1)? == 1;
                *flag = used || bits.read(1)? == 1;
            }
            let mut s0 = Vec::new();
            let mut s1 = Vec::new();
            // Reference picture POC order in H.265 §7.4.8:
            // j in 0..prev_s0.len() -> prev_s0[j]
            // j in prev_s0.len()..prev_n -> prev_s1[j - prev_s0.len()]
            // j == prev_n -> 0
            let ref_poc = |j: usize| -> i64 {
                if j < prev_s0.len() {
                    prev_s0[j]
                } else if j < prev_n {
                    prev_s1[j - prev_s0.len()]
                } else {
                    0
                }
            };
            // S0: descending through prev_s1, then j = prev_n (0), then ascending prev_s0.
            for j in (prev_s0.len()..prev_n).rev() {
                let dpoc = ref_poc(j) + delta_rps;
                if flags[j] {
                    if dpoc == 0 {
                        return None;
                    }
                    if dpoc < 0 {
                        s0.push(dpoc);
                    }
                }
            }
            if flags[prev_n] {
                if delta_rps == 0 {
                    return None;
                }
                if delta_rps < 0 {
                    s0.push(delta_rps);
                }
            }
            for (j, &flag) in flags.iter().enumerate().take(prev_s0.len()) {
                let dpoc = ref_poc(j) + delta_rps;
                if flag {
                    if dpoc == 0 {
                        return None;
                    }
                    if dpoc < 0 {
                        s0.push(dpoc);
                    }
                }
            }
            // S1: descending through prev_s0, then j = prev_n (0), then ascending prev_s1.
            for j in (0..prev_s0.len()).rev() {
                let dpoc = ref_poc(j) + delta_rps;
                if flags[j] && dpoc > 0 {
                    s1.push(dpoc);
                }
            }
            if flags[prev_n] && delta_rps > 0 {
                s1.push(delta_rps);
            }
            for (j, &flag) in flags.iter().enumerate().take(prev_n).skip(prev_s0.len()) {
                let dpoc = ref_poc(j) + delta_rps;
                if flag && dpoc > 0 {
                    s1.push(dpoc);
                }
            }
            if s0.len() + s1.len() > 64 {
                return None;
            }
            rps_s0.push(s0);
            rps_s1.push(s1);
        } else {
            let num_neg = bits.ue()? as usize;
            let num_pos = bits.ue()? as usize;
            let total = num_neg.checked_add(num_pos)?;
            if total > 64 {
                return None;
            }
            let mut s0 = Vec::with_capacity(num_neg);
            let mut prev = 0i64;
            for _ in 0..num_neg {
                let d = bits.ue()?;
                if d > 32_767 {
                    return None;
                }
                bits.skip(1)?; // used_by_curr_pic_s0_flag
                prev -= i64::from(d) + 1;
                s0.push(prev);
            }
            let mut s1 = Vec::with_capacity(num_pos);
            let mut prev = 0i64;
            for _ in 0..num_pos {
                let d = bits.ue()?;
                if d > 32_767 {
                    return None;
                }
                bits.skip(1)?; // used_by_curr_pic_s1_flag
                prev += i64::from(d) + 1;
                s1.push(prev);
            }
            rps_s0.push(s0);
            rps_s1.push(s1);
        }
    }
    if bits.read(1)? == 1 {
        // long_term_ref_pics_present_flag
        let num_lt = bits.ue()?;
        if num_lt > 32 {
            return None;
        }
        for _ in 0..num_lt {
            bits.skip(max_poc_bits + 1)?; // lt_ref_pic_poc_lsb_sps + used_by_curr_pic_lt_sps_flag
        }
    }
    bits.skip(2)?; // sps_temporal_mvp_enabled_flag, strong_intra_smoothing_enabled_flag
    if bits.read(1)? == 0 {
        // vui_parameters_present_flag == 0
        return Some(Vui::default());
    }
    if bits.read(1)? == 1 && bits.read(8)? == 255 {
        // aspect_ratio_info_present_flag && Extended_SAR
        bits.skip(32)?; // sar_width, sar_height
    }
    if bits.read(1)? == 1 {
        bits.skip(1)?; // overscan_appropriate_flag
    }
    if bits.read(1)? == 0 {
        // video_signal_type_present_flag == 0
        return Some(Vui::default());
    }
    bits.skip(3)?; // video_format
    let full_range = Some(bits.read(1)? == 1);
    if bits.read(1)? == 0 {
        // colour_description_present_flag == 0
        return Some(Vui {
            primaries: None,
            transfer: None,
            matrix: None,
            full_range,
        });
    }
    Some(Vui {
        primaries: Some(bits.read(8)? as u8),
        transfer: Some(bits.read(8)? as u8),
        matrix: Some(bits.read(8)? as u8),
        full_range,
    })
}

/// Skips `scaling_list_data()` (H.265 7.3.4). `se(v)` consumes the same bits as `ue(v)`.
fn skip_scaling_list_data(bits: &mut Bits<'_>) -> Option<()> {
    for size_id in 0..4usize {
        let step = if size_id == 3 { 3 } else { 1 };
        for _ in (0..6).step_by(step) {
            if bits.read(1)? == 0 {
                bits.ue()?;
            } else {
                let coef_num = 64.min(1usize << (4 + (size_id << 1)));
                if size_id > 1 {
                    bits.ue()?; // scaling_list_dc_coef_minus8
                }
                for _ in 0..coef_num {
                    bits.ue()?; // scaling_list_delta_coef
                }
            }
        }
    }
    Some(())
}

/// A reader of an RBSP's bits, most significant first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn skip(&mut self, n: usize) -> Option<()> {
        self.at = self.at.checked_add(n)?;
        (self.at <= self.data.len() * 8).then_some(())
    }

    /// `n` bits, at most 32, as a number.
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u64;
        for _ in 0..n {
            let byte = self.data.get(self.at / 8)?;
            v = v << 1 | u64::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        u32::try_from(v).ok()
    }

    /// An unsigned Exp-Golomb number (`ue(v)`) of at most 32 bits.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let v = (1u64 << zeros) - 1 + u64::from(self.read(zeros)?);
        u32::try_from(v).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `hvcC` of 8-bit 4:2:0 with 4-byte lengths and one array of `nals`.
    fn hvcc(nals: &[&[u8]]) -> Vec<u8> {
        let mut record = vec![1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 0x5a];
        record.extend([0xf0, 0, 0xfc, 0xfd, 0xf8, 0xf8, 0, 0, 0x0f, 1]);
        record.extend([0xa1, 0, nals.len() as u8]);
        for nal in nals {
            record.extend((nal.len() as u16).to_be_bytes());
            record.extend(*nal);
        }
        record
    }

    /// An SPS NAL unit coding `width` × `height` in 4:2:0, with `sub_layers`
    /// sub-layers each giving its profile and level; cut off after the size,
    /// as only that is read, and escaped as an encoder would.
    fn sps(sub_layers: u32, width: u32, height: u32) -> Vec<u8> {
        let mut bits = Vec::new();
        let mut put = |v: u64, n: u32| bits.extend((0..n).rev().map(|i| (v >> i & 1) as u8));
        put(0, 4);
        put(sub_layers.into(), 3);
        put(1, 1);
        put(0x0160_0000_0000, 48); // profile Main, then flags
        put(0, 48);
        if sub_layers > 0 {
            put(0b11_1111_1111_1111 >> (14 - 2 * sub_layers), 2 * sub_layers);
            put(0, 2 * (8 - sub_layers));
            for _ in 0..sub_layers {
                put(0, 44);
                put(0, 44);
                put(0x5a, 8);
            }
        }
        let mut ue = |v: u32| {
            let v = u64::from(v) + 1;
            let n = 64 - v.leading_zeros();
            put(0, n - 1);
            put(v, n);
        };
        ue(0);
        ue(1);
        ue(width);
        ue(height);
        put(1, 1);
        bits.resize(bits.len().next_multiple_of(8), 0);
        let rbsp: Vec<u8> = bits
            .chunks(8)
            .map(|b| b.iter().fold(0, |a, b| a << 1 | b))
            .collect();
        let mut nal = vec![0x42, 0x01];
        let mut zeros = 0;
        for b in rbsp {
            if zeros >= 2 && b <= 3 {
                nal.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            nal.push(b);
        }
        nal
    }

    #[test]
    fn a_configuration_records_depth_chroma_and_coded_sizes_are_read() {
        let config = Config::read(&hvcc(&[&sps(0, 4032, 3024), &[0x44, 1]])).unwrap();
        assert_eq!((config.depth, config.chroma, config.length_size), (8, 1, 4));
        assert_eq!(config.coded, [(4032, 3024)]);
        let mut ten_bit = hvcc(&[]);
        ten_bit[17] = 0xfa;
        assert_eq!(Config::read(&ten_bit).unwrap().depth, 10);
    }

    #[test]
    fn a_configuration_record_cut_off_or_of_another_version_is_not_read() {
        let record = hvcc(&[&sps(0, 64, 64)]);
        assert_eq!(Config::read(&record[..record.len() - 1]), None);
        assert_eq!(Config::read(&record[..20]), None);
        let mut version = record.clone();
        version[0] = 2;
        assert_eq!(Config::read(&version), None);
        // A length of 3 bytes is not one HEVC allows.
        let mut three = record;
        three[21] = 0x0e;
        assert_eq!(Config::read(&three), None);
        // Nor is one larger than parameter sets and SEI take.
        let large = vec![0x4e; 0xffff];
        assert!(Config::read(&hvcc(&[&large[..MAX_CONFIG - 30]])).is_some());
        assert_eq!(Config::read(&hvcc(&[&large[..MAX_CONFIG]])), None);
        // Nor one with an SPS cut off before its size.
        assert_eq!(Config::read(&hvcc(&[&sps(0, 64, 64)[..14]])), None);
    }

    #[test]
    fn an_sps_size_is_read_with_sub_layers_and_emulation_prevention() {
        for sub_layers in [0, 1, 6] {
            for size in [(4032, 3024), (64, 64), (4096, 1), (1, 1)] {
                let nal = sps(sub_layers, size.0, size.1);
                assert_eq!(sps_size(&nal), Some(Some(size)), "{sub_layers} {size:?}");
            }
        }
        // Another NAL unit type is not an SPS.
        assert_eq!(sps_size(&[0x44, 1, 0xc0]), Some(None));
    }

    /// The fixtures' own, from libheif's x265: 64×64 pictures cropped to
    /// 16×12, a grid's 64×64 tiles, and wide.heic's 192×128.
    #[test]
    fn the_fixtures_sps_sizes_are_read() {
        let fixtures =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats");
        for (name, size) in [
            ("metadata.heic", (64, 64)),
            ("ten-bit.heic", (64, 64)),
            ("grid.heic", (64, 64)),
            ("wide.heic", (192, 128)),
        ] {
            let bytes = std::fs::read(fixtures.join(name)).unwrap();
            let at = bytes.windows(4).position(|w| w == b"hvcC").unwrap();
            let len = u32::from_be_bytes(bytes[at - 4..at].try_into().unwrap()) as usize;
            let config = Config::read(&bytes[at + 4..at - 4 + len]).unwrap();
            assert_eq!(config.coded, [size], "{name}");
            assert!(config.vui.is_some(), "{name}");
        }
    }

    /// The HDR HEIC fixtures' SPS VUI color descriptions are read as encoded.
    #[test]
    fn the_hdr_fixtures_sps_vui_is_read() {
        let fixtures =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats");
        for (name, expected) in [
            (
                "hdr-pq-icc.heic",
                Vui {
                    primaries: Some(1),
                    transfer: Some(13),
                    matrix: Some(6),
                    full_range: Some(true),
                },
            ),
            (
                "hdr-pq-nclx-icc.heic",
                Vui {
                    primaries: Some(9),
                    transfer: Some(16),
                    matrix: Some(9),
                    full_range: Some(true),
                },
            ),
            (
                "hdr-pq.heic",
                Vui {
                    primaries: Some(9),
                    transfer: Some(16),
                    matrix: Some(9),
                    full_range: Some(true),
                },
            ),
            (
                "hdr-hlg.heic",
                Vui {
                    primaries: Some(9),
                    transfer: Some(18),
                    matrix: Some(9),
                    full_range: Some(true),
                },
            ),
            (
                "hdr-pq-p3.heic",
                Vui {
                    primaries: Some(12),
                    transfer: Some(16),
                    matrix: Some(9),
                    full_range: Some(true),
                },
            ),
            (
                "hdr-pq-dci.heic",
                Vui {
                    primaries: Some(11),
                    transfer: Some(16),
                    matrix: Some(9),
                    full_range: Some(true),
                },
            ),
        ] {
            let bytes = std::fs::read(fixtures.join(name)).unwrap();
            let at = bytes.windows(4).position(|w| w == b"hvcC").unwrap();
            let len = u32::from_be_bytes(bytes[at - 4..at].try_into().unwrap()) as usize;
            let config = Config::read(&bytes[at + 4..at - 4 + len]).unwrap();
            assert_eq!(config.vui, Some(expected), "{name}");
        }
    }

    /// A full synthetic SPS carrying optional VUI parameters, short-term RPS, and
    /// conformance window is parsed through its color description, and disagreeing
    /// SPSs in one `hvcC` yield `vui: None`.
    #[test]
    fn sps_vui_handles_absent_present_and_disagreeing_vui() {
        type VuiSpec = (bool, Option<(u8, u8, u8)>);
        let make_sps = |vui: Option<VuiSpec>| -> Vec<u8> {
            fn put(bits: &mut Vec<u8>, v: u64, n: u32) {
                bits.extend((0..n).rev().map(|i| (v >> i & 1) as u8));
            }
            fn ue(bits: &mut Vec<u8>, v: u32) {
                let v = u64::from(v) + 1;
                let n = 64 - v.leading_zeros();
                put(bits, 0, n - 1);
                put(bits, v, n);
            }
            let mut bits = Vec::new();
            put(&mut bits, 0, 4); // vps_id
            put(&mut bits, 0, 3); // max_sub_layers_minus1
            put(&mut bits, 1, 1); // temporal_id_nesting
            put(&mut bits, 0x0160_0000_0000, 48);
            put(&mut bits, 0, 48);
            ue(&mut bits, 0); // sps_id
            ue(&mut bits, 1); // chroma_format_idc = 4:2:0
            ue(&mut bits, 64); // width
            ue(&mut bits, 64); // height
            put(&mut bits, 1, 1); // conformance_window_flag
            ue(&mut bits, 0);
            ue(&mut bits, 0);
            ue(&mut bits, 0);
            ue(&mut bits, 16);
            ue(&mut bits, 2); // bit_depth_luma_minus8 = 10-bit
            ue(&mut bits, 2); // bit_depth_chroma_minus8
            ue(&mut bits, 4); // log2_max_pic_order_cnt_lsb_minus4
            put(&mut bits, 1, 1); // sps_sub_layer_ordering_info_present_flag
            ue(&mut bits, 1);
            ue(&mut bits, 0);
            ue(&mut bits, 0);
            for _ in 0..6 {
                ue(&mut bits, 0);
            }
            put(&mut bits, 0, 1); // scaling_list_enabled_flag
            put(&mut bits, 0, 1); // amp
            put(&mut bits, 1, 1); // sao
            put(&mut bits, 0, 1); // pcm
            ue(&mut bits, 2); // num_short_term_ref_pic_sets = 2 (one direct, one inter-predicted)
            ue(&mut bits, 1); // rps[0] num_neg = 1
            ue(&mut bits, 0); // rps[0] num_pos = 0
            ue(&mut bits, 0); // delta_poc_s0_minus1
            put(&mut bits, 1, 1); // used_by_curr_pic_s0_flag
            put(&mut bits, 1, 1); // rps[1] inter_ref_pic_set_prediction_flag = 1
            put(&mut bits, 1, 1); // delta_rps_sign = 1 (deltaRps = -1, so j=0 -> dPoc=-2)
            ue(&mut bits, 0); // abs_delta_rps_minus1
            put(&mut bits, 1, 1); // j=0 used=1
            put(&mut bits, 0, 1); // j=1 used=0
            put(&mut bits, 0, 1); // j=1 use_delta=0
            put(&mut bits, 0, 1); // long_term_ref_pics_present_flag
            put(&mut bits, 0, 1); // temporal_mvp
            put(&mut bits, 1, 1); // strong_intra_smoothing
            match vui {
                None => put(&mut bits, 0, 1), // vui_parameters_present_flag = 0
                Some((full_range, colour)) => {
                    put(&mut bits, 1, 1); // vui_parameters_present_flag = 1
                    put(&mut bits, 1, 1); // aspect_ratio_info_present_flag = 1
                    put(&mut bits, 255, 8); // Extended_SAR
                    put(&mut bits, 1, 16);
                    put(&mut bits, 1, 16);
                    put(&mut bits, 0, 1); // overscan_info_present_flag = 0
                    put(&mut bits, 1, 1); // video_signal_type_present_flag = 1
                    put(&mut bits, 5, 3); // video_format = unspecified
                    put(&mut bits, u64::from(full_range), 1);
                    match colour {
                        None => put(&mut bits, 0, 1),
                        Some((p, t, m)) => {
                            put(&mut bits, 1, 1);
                            put(&mut bits, u64::from(p), 8);
                            put(&mut bits, u64::from(t), 8);
                            put(&mut bits, u64::from(m), 8);
                        }
                    }
                }
            }
            put(&mut bits, 0, 1); // sps_extension_present_flag
            put(&mut bits, 1, 1); // rbsp_stop_one_bit
            bits.resize(bits.len().next_multiple_of(8), 0);
            let rbsp: Vec<u8> = bits
                .chunks(8)
                .map(|b| b.iter().fold(0, |a, b| a << 1 | b))
                .collect();
            let mut nal = vec![0x42, 0x01];
            let mut zeros = 0;
            for b in rbsp {
                if zeros >= 2 && b <= 3 {
                    nal.push(3);
                    zeros = 0;
                }
                zeros = if b == 0 { zeros + 1 } else { 0 };
                nal.push(b);
            }
            nal
        };

        let no_vui = make_sps(None);
        assert_eq!(
            Config::read(&hvcc(&[&no_vui])).unwrap().vui,
            Some(Vui::default())
        );

        let range_only = make_sps(Some((true, None)));
        assert_eq!(
            Config::read(&hvcc(&[&range_only])).unwrap().vui,
            Some(Vui {
                primaries: None,
                transfer: None,
                matrix: None,
                full_range: Some(true),
            })
        );

        let cl = make_sps(Some((true, Some((9, 16, 10)))));
        assert_eq!(
            Config::read(&hvcc(&[&cl])).unwrap().vui,
            Some(Vui {
                primaries: Some(9),
                transfer: Some(16),
                matrix: Some(10),
                full_range: Some(true),
            })
        );

        // Two SPSs with different matrices yield `vui: None`.
        let ncl = make_sps(Some((true, Some((9, 16, 9)))));
        assert_eq!(Config::read(&hvcc(&[&cl, &ncl])).unwrap().vui, None);

        // Non-base-layer SPS (`nuh_layer_id != 0`) fails closed on VUI (`vui: None`).
        let mut non_base = ncl.clone();
        non_base[1] |= 0x08;
        assert_eq!(Config::read(&hvcc(&[&non_base])).unwrap().vui, None);

        // In-band SPS carrying a differing VUI is rejected when `expected_vui` is set.
        let expected_ncl = Vui {
            primaries: Some(9),
            transfer: Some(16),
            matrix: Some(9),
            full_range: Some(true),
        };
        let mut inband_ok = Vec::new();
        inband_ok.extend((ncl.len() as u32).to_be_bytes());
        inband_ok.extend(&ncl);
        assert_eq!(
            largest_coded_in(&inband_ok, 4, Some(expected_ncl)),
            Some(64 * 64)
        );
        let mut inband_bad = Vec::new();
        inband_bad.extend((cl.len() as u32).to_be_bytes());
        inband_bad.extend(&cl);
        assert_eq!(largest_coded_in(&inband_bad, 4, Some(expected_ncl)), None);

        // Inter-predicted RPS with `dPoc == 0` fails closed (`vui: None`) rather than
        // over-counting `NumDeltaPocs` and desynchronizing before VUI.
        let dpoc_zero_sps = {
            fn put(bits: &mut Vec<u8>, v: u64, n: u32) {
                bits.extend((0..n).rev().map(|i| (v >> i & 1) as u8));
            }
            fn ue(bits: &mut Vec<u8>, v: u32) {
                let v = u64::from(v) + 1;
                let n = 64 - v.leading_zeros();
                put(bits, 0, n - 1);
                put(bits, v, n);
            }
            let mut bits = Vec::new();
            put(&mut bits, 0, 4);
            put(&mut bits, 0, 3);
            put(&mut bits, 1, 1);
            put(&mut bits, 0x0160_0000_0000, 48);
            put(&mut bits, 0, 48);
            ue(&mut bits, 0);
            ue(&mut bits, 1);
            ue(&mut bits, 64);
            ue(&mut bits, 64);
            put(&mut bits, 0, 1); // no conformance window
            ue(&mut bits, 2);
            ue(&mut bits, 2);
            ue(&mut bits, 4);
            put(&mut bits, 1, 1);
            ue(&mut bits, 1);
            ue(&mut bits, 0);
            ue(&mut bits, 0);
            for _ in 0..6 {
                ue(&mut bits, 0);
            }
            put(&mut bits, 0, 1);
            put(&mut bits, 0, 1);
            put(&mut bits, 1, 1);
            put(&mut bits, 0, 1);
            ue(&mut bits, 3); // num_short_term_ref_pic_sets = 3
            // rps[0]: DeltaPocS0 = [-1]
            ue(&mut bits, 1);
            ue(&mut bits, 0);
            ue(&mut bits, 0);
            put(&mut bits, 1, 1);
            // rps[1]: inter, deltaRps = +1 -> j=0 gives dPoc = -1 + 1 = 0 with used=1!
            put(&mut bits, 1, 1);
            put(&mut bits, 0, 1);
            ue(&mut bits, 0);
            put(&mut bits, 1, 1); // j=0 used=1 (dPoc == 0)
            put(&mut bits, 1, 1); // j=1 used=1 (dPoc == +1)
            // rps[2]: inter, 2 entries, followed by VUI with matrix=14 (ICtCp)
            put(&mut bits, 1, 1);
            put(&mut bits, 0, 1);
            ue(&mut bits, 0);
            put(&mut bits, 0, 1);
            put(&mut bits, 0, 1);
            put(&mut bits, 0, 1);
            put(&mut bits, 0, 1);
            put(&mut bits, 0, 1); // long_term
            put(&mut bits, 0, 1); // temporal_mvp
            put(&mut bits, 0, 1); // strong_intra
            put(&mut bits, 1, 1); // vui_present
            put(&mut bits, 0, 1); // aspect
            put(&mut bits, 0, 1); // overscan
            put(&mut bits, 1, 1); // video_signal_type
            put(&mut bits, 5, 3);
            put(&mut bits, 1, 1); // full_range
            put(&mut bits, 1, 1); // colour_desc
            put(&mut bits, 9, 8);
            put(&mut bits, 16, 8);
            put(&mut bits, 14, 8); // ICtCp
            put(&mut bits, 0, 1);
            put(&mut bits, 1, 1);
            bits.resize(bits.len().next_multiple_of(8), 0);
            let rbsp: Vec<u8> = bits
                .chunks(8)
                .map(|b| b.iter().fold(0, |a, b| a << 1 | b))
                .collect();
            let mut nal = vec![0x42, 0x01];
            let mut zeros = 0;
            for b in rbsp {
                if zeros >= 2 && b <= 3 {
                    nal.push(3);
                    zeros = 0;
                }
                zeros = if b == 0 { zeros + 1 } else { 0 };
                nal.push(b);
            }
            nal
        };
        assert_eq!(Config::read(&hvcc(&[&dpoc_zero_sps])).unwrap().vui, None);
    }

    #[test]
    fn the_sps_in_an_items_nal_units_are_found() {
        let mut data = Vec::new();
        for nal in [&[0x26, 1, 0xaf][..], &sps(0, 192, 128), &[0x4e, 1, 5]] {
            data.extend((nal.len() as u32).to_be_bytes());
            data.extend(nal);
        }
        assert_eq!(largest_coded_in(&data, 4, None), Some(192 * 128));
        // The largest of several.
        let mut more = data.clone();
        for nal in [sps(0, 4032, 3024), sps(0, 64, 64)] {
            more.extend((nal.len() as u32).to_be_bytes());
            more.extend(nal);
        }
        assert_eq!(largest_coded_in(&more, 4, None), Some(4032 * 3024));
        // A unit cut off is no picture to decode.
        assert_eq!(largest_coded_in(&data[..data.len() - 1], 4, None), None);
        assert_eq!(largest_coded_in(&[], 4, None), Some(0));
    }
}
