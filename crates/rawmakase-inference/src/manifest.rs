//! The pinned contract of AI Denoise's model, and the file record every model pack
//! is made of.
//!
//! Everything AI Denoise's tiler, gain fit and installer need to know about its model
//! lives here; nothing else in the crate hard-codes a size, a tensor name or a file.
//! The selection models' contracts are `rawmakase-selection`'s.

use rawmakase_pack::PinnedFile;

/// AI Denoise's model contract: RawNIND UtNet2 (Bayer), which denoises and demosaics a
/// Bayer mosaic in one pass. Everything the tiler, the gain fit and the installer need.
#[derive(Debug, Clone, Copy)]
pub struct DenoiseSpec {
    pub id: &'static str,
    /// Version of the adapter: the model file, the packing, tiling, mirror padding, gain
    /// rule and assembly. Part of every cache key, so a change here recomputes results.
    pub version: u32,
    /// The ONNX graph.
    pub model: PinnedFile,
    /// The licence, the credit (`NOTICE`, the bytes of [`DenoiseSpec::attribution`] and a
    /// line feed) and the model card, installed and verified with the model: an installed
    /// model always carries its credit.
    pub notices: [PinnedFile; 3],
    pub input: &'static str,
    pub output: &'static str,
    /// Packed side of a tile: the graph's input is `[1, 4, tile, tile]` (R, G1, G2, B
    /// planes of an RGGB mosaic) and its output `[1, 3, 2 × tile, 2 × tile]`.
    pub tile: usize,
    /// Packed pixels of context on each side of a tile's kept core.
    pub overlap: usize,
    /// The providers the model may run on. darktable pins it to CoreML's CPU units, as its
    /// activations overflow half precision; ONNX Runtime's CoreML ML Program runs in
    /// single precision on the GPU, which phase 0 measured equal to the CPU (see
    /// docs/rendering-quality.md#ai-denoise).
    pub providers: &'static [crate::runtime::Provider],
    pub license: &'static str,
    /// The credit, shown before the download, in the Detail panel and in About, and
    /// installed as `NOTICE`: the one text every place shows.
    pub attribution: &'static str,
}

/// The mirror's commit that holds `rawnind-utnet2-bayer/`.
pub const DENOISE_MIRROR: &str =
    "https://huggingface.co/pch/rawmakase-models/resolve/ce76dbfa066e6eafb1162048613534ae204346b3";

macro_rules! denoise_file {
    ($name:literal, $size:expr, $sha:expr) => {
        PinnedFile {
            name: $name,
            size_bytes: $size,
            sha256: $sha,
            url: concat!(
                "https://huggingface.co/pch/rawmakase-models/resolve/ce76dbfa066e6eafb1162048613534ae204346b3",
                "/rawnind-utnet2-bayer/",
                $name
            ),
            // The mirror is the only source: no release asset holds these files.
            fallback: None,
        }
    };
}

/// RawNIND UtNet2 (Bayer), by Benoit Brummer (UCLouvain), from rawnind_jddc at
/// `e80fb7b14dc440bba38c01f312fd3cc02deb566c`: checkpoint
/// `DenoiserTrainingBayerToProfiledRGB_4ch_2024-02-21-bayer_ms-ssim_mgout_notrans_valeither_-4`
/// (iteration 4350000, SHA-256
/// `c1f7de3de24cb12f4803ee65e11cfb467e9a5b80c3cb7126746ef026106c15e0`), converted to
/// ONNX with darktable-ai `76513a1e379b4265007bae768825b9a581944ff8`
/// `models/rawdenoise-nind/convert.py --in-channels 4 --funit 32 --activation LeakyReLU
/// --opset 20 --height 512 --width 512 --static`; its initializers equal the checkpoint's
/// state dict bit for bit. Taken and redistributed under CC BY 4.0, one of the author's
/// two licences for the weights (docs/dependencies.md).
pub const RAWNIND: DenoiseSpec = DenoiseSpec {
    id: "rawnind-utnet2-bayer",
    version: 1,
    model: denoise_file!(
        "model_bayer.onnx",
        31_057_086,
        "5111f19a66a9377002e2ff4ca87de8e3303085b33e6dc11746e42ce811bf6cc1"
    ),
    notices: [
        denoise_file!(
            "LICENSE",
            18_657,
            "9ba9550ad48438d0836ddab3da480b3b69ffa0aac7b7878b5a0039e7ab429411"
        ),
        denoise_file!("NOTICE", NOTICE_BYTES, NOTICE_SHA256),
        denoise_file!("MODEL_CARD.md", MODEL_CARD_BYTES, MODEL_CARD_SHA256),
    ],
    input: "input",
    output: "output",
    tile: 512,
    overlap: 64,
    providers: &[
        crate::runtime::Provider::Cpu,
        crate::runtime::Provider::CoreML,
        crate::runtime::Provider::WebGpu,
    ],
    license: "CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/), one of the author's two \
              licences for the weights (GPL-3.0 or CC BY 4.0); RAWmakase takes CC BY 4.0.",
    attribution: RAWNIND_CREDIT,
};

/// The credit text, once (see [`DenoiseSpec::attribution`]).
const RAWNIND_CREDIT: &str = "AI Denoise uses RawNIND by Benoit Brummer (UCLouvain), model \
UtNet2 (Bayer), licensed under CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/). \
Source: https://github.com/trougnouf/rawnind_jddc. Paper: Benoit Brummer and Christophe De \
Vleeschouwer, Joint Denoising, Demosaicing, and Compression: A Recommended Paradigm for \
Learning-Based Image Workflows (EUVIP 2026); preprint Learning Joint Denoising, Demosaicing, \
and Compression from the Raw Natural Image Noise Dataset, arXiv:2501.08924 \
(https://arxiv.org/abs/2501.08924). Trained on the RawNIND dataset \
(https://doi.org/10.14428/DVN/DEQCIM). Converted by RAWmakase from the original PyTorch \
checkpoint to ONNX; the weights are unchanged. Provided as is, without warranties. RAWmakase \
is not endorsed by the authors.";
const NOTICE_BYTES: u64 = RAWNIND_CREDIT.len() as u64 + 1;
const NOTICE_SHA256: &str = "809b7f8aac9b4bf7134e7543de867b031f194895b280efebe0206e1ddca868e6";
const MODEL_CARD_BYTES: u64 = 3_670;
const MODEL_CARD_SHA256: &str = "3c2d3d55e8bb0d6b4d0b1e5e357ce2cb4aa0e5f0dd6383cd6bf46c44f755ddf6";

/// Every file AI Denoise needs, in a folder of its own.
pub fn denoise_files() -> Vec<PinnedFile> {
    std::iter::once(RAWNIND.model)
        .chain(RAWNIND.notices)
        .collect()
}

/// AI Upscale's model contract: SPAN 2× (`spanx2_ch48`), which upscales RGB tiles by 2×.
/// Everything the tiler and installer need lives here.
#[derive(Debug, Clone, Copy)]
pub struct UpscaleSpec {
    pub id: &'static str,
    /// Version of the adapter: the model file, tiling, mirror padding, companding and
    /// assembly. Part of every cache key, so a change here recomputes results.
    pub version: u32,
    /// The ONNX graph.
    pub model: PinnedFile,
    /// The licence, credit (`NOTICE`, the bytes of [`UpscaleSpec::attribution`] and a
    /// line feed) and model card, installed and verified with the model.
    pub notices: [PinnedFile; 3],
    pub input: &'static str,
    pub output: &'static str,
    /// Input side of a static square tile: `[1, 3, tile, tile]` in,
    /// `[1, 3, scale × tile, scale × tile]` out.
    pub tile: usize,
    /// Input pixels of mirrored or real context on each side of a tile's kept core.
    pub overlap: usize,
    /// Integer upscaling factor (2 for 2×).
    pub scale: usize,
    /// Providers the model may run on.
    pub providers: &'static [crate::runtime::Provider],
    pub license: &'static str,
    /// The credit text shown in the UI and installed as `NOTICE`.
    pub attribution: &'static str,
}

/// The mirror's commit that holds `span-x2-ch48/`.
pub const UPSCALE_MIRROR: &str =
    "https://huggingface.co/pch/rawmakase-models/resolve/b30064fadff9b0fcd86efbd547e5a7de7d188459";

macro_rules! upscale_file {
    ($name:literal, $size:expr, $sha:expr) => {
        PinnedFile {
            name: $name,
            size_bytes: $size,
            sha256: $sha,
            url: concat!(
                "https://huggingface.co/pch/rawmakase-models/resolve/b30064fadff9b0fcd86efbd547e5a7de7d188459",
                "/span-x2-ch48/",
                $name
            ),
            fallback: None,
        }
    };
}

/// Official `spanx2_ch48` (SPAN 2×, 48 feature channels, Apache-2.0), converted from
/// pinned `2x-spanx2-ch48.pth` (`0b20caeea7af5507ec3bdc63ff5a141a28506279d2cfec909c417ecb308d3f93`)
/// to static `512×512 → 1024×1024` opset-17 ONNX via `scripts/models/export_span_x2.py`.
pub const SPAN_X2: UpscaleSpec = UpscaleSpec {
    id: "span-x2-ch48",
    version: 1,
    model: upscale_file!(
        "model_x2.onnx",
        1_656_556,
        "51ddc75f7edd818753c176bdfb4a1f57a09f133cf1aff981c108b19928f95e10"
    ),
    notices: [
        upscale_file!(
            "LICENSE",
            11_358,
            "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"
        ),
        upscale_file!("NOTICE", UPSCALE_NOTICE_BYTES, UPSCALE_NOTICE_SHA256),
        upscale_file!(
            "MODEL_CARD.md",
            UPSCALE_MODEL_CARD_BYTES,
            UPSCALE_MODEL_CARD_SHA256
        ),
    ],
    input: "input",
    output: "output",
    tile: 512,
    overlap: 24,
    scale: 2,
    providers: &[
        crate::runtime::Provider::Cpu,
        crate::runtime::Provider::CoreML,
        crate::runtime::Provider::WebGpu,
    ],
    license: "Apache License 2.0 (https://www.apache.org/licenses/LICENSE-2.0).",
    attribution: SPAN_X2_CREDIT,
};

/// The credit text for AI Upscale, once (see [`UpscaleSpec::attribution`]).
const SPAN_X2_CREDIT: &str = "AI Upscale uses SPAN (Swift Parameter-free Attention Network, \
spanx2_ch48) by Cheng Wan, Hongyuan Yu, Zhiqi Li, Yihang Chen, Yajun Zou, Yuqing Liu, \
Xuanwu Yin, and Kunlong Zuo, licensed under the Apache License 2.0 \
(https://www.apache.org/licenses/LICENSE-2.0). Source: https://github.com/hongyuanyu/SPAN. \
Paper: Cheng Wan et al., Swift Parameter-free Attention Network for Efficient \
Super-Resolution, CVPR Workshops (NTIRE 2024), arXiv:2311.12770 \
(https://arxiv.org/abs/2311.12770). Converted by RAWmakase from the original PyTorch \
checkpoint (2x-spanx2-ch48.pth) to static 512x512 ONNX; the weights are unchanged. \
Provided as is, without warranties. RAWmakase is not endorsed by the authors.";
const UPSCALE_NOTICE_BYTES: u64 = SPAN_X2_CREDIT.len() as u64 + 1;
const UPSCALE_NOTICE_SHA256: &str =
    "689e1de5147866714bd419b600a1eb3589361eab0d8dd7e82dcf972c0fe883b3";
const UPSCALE_MODEL_CARD_BYTES: u64 = 2_259;
const UPSCALE_MODEL_CARD_SHA256: &str =
    "2a254720e35bed277eb4112499f7b1f1a336f777ab2ee7f09d88c6d9c045f627";

/// Every file AI Upscale needs, in a folder of its own.
pub fn upscale_files() -> Vec<PinnedFile> {
    std::iter::once(SPAN_X2.model)
        .chain(SPAN_X2.notices)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_denoiser_is_pinned_and_its_notice_is_the_manifests_credit() {
        use sha2::{Digest, Sha256};
        let files = denoise_files();
        assert_eq!(
            files.iter().map(|f| f.name).collect::<Vec<_>>(),
            ["model_bayer.onnx", "LICENSE", "NOTICE", "MODEL_CARD.md"]
        );
        for file in &files {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(file.url.starts_with(DENOISE_MIRROR), "{}", file.url);
            assert!(
                file.url
                    .ends_with(&format!("/rawnind-utnet2-bayer/{}", file.name))
            );
            assert_eq!(file.fallback, None, "{}", file.name);
        }
        let commit = DENOISE_MIRROR.rsplit('/').next().unwrap();
        assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
        // NOTICE is the credit text and a line feed, byte for byte: the one text.
        let notice = format!("{}\n", RAWNIND.attribution);
        assert_eq!(RAWNIND.notices[1].size_bytes, notice.len() as u64);
        let digest: String = Sha256::digest(notice.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(RAWNIND.notices[1].sha256, digest);
        assert!(RAWNIND.attribution.contains("Benoit Brummer"));
        assert!(RAWNIND.attribution.contains("CC BY 4.0"));
        assert!(RAWNIND.attribution.contains("not endorsed"));
    }

    #[test]
    fn the_upscaler_is_pinned_and_its_notice_is_the_manifests_credit() {
        use sha2::{Digest, Sha256};
        let files = upscale_files();
        assert_eq!(
            files.iter().map(|f| f.name).collect::<Vec<_>>(),
            ["model_x2.onnx", "LICENSE", "NOTICE", "MODEL_CARD.md"]
        );
        for file in &files {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(file.url.starts_with(UPSCALE_MIRROR), "{}", file.url);
            assert!(file.url.ends_with(&format!("/span-x2-ch48/{}", file.name)));
            assert_eq!(file.fallback, None, "{}", file.name);
        }
        let commit = UPSCALE_MIRROR.rsplit('/').next().unwrap();
        assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
        let notice = format!("{}\n", SPAN_X2.attribution);
        assert_eq!(SPAN_X2.notices[1].size_bytes, notice.len() as u64);
        let digest: String = Sha256::digest(notice.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(SPAN_X2.notices[1].sha256, digest);
        assert!(SPAN_X2.attribution.contains("SPAN"));
        assert!(SPAN_X2.attribution.contains("Apache License 2.0"));
        assert!(SPAN_X2.attribution.contains("not endorsed"));
        assert_eq!(SPAN_X2.tile, 512);
        assert_eq!(SPAN_X2.overlap, 24);
        assert_eq!(SPAN_X2.scale, 2);
    }
}
