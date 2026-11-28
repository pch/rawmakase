//! The pinned contract of the face models, and the files their pack is made of.
//!
//! Everything detection, alignment, embedding, grouping and the installer need to know
//! about the two models lives here; nothing else in the crate hard-codes a size, a
//! tensor name, a threshold or a file. [`FACES`] is the pair RAWmakase runs: YuNet
//! (OpenCV Zoo, MIT) finds faces and their five landmarks, SFace (OpenCV Zoo,
//! Apache-2.0) turns each aligned face into a 128-number vector.

use rawmakase_inference::ModelFile;

/// The face detector's contract: one graph from a letterboxed BGR image to scores, boxes
/// and landmarks on three grids.
#[derive(Debug, Clone, Copy)]
pub struct DetectorSpec {
    pub id: &'static str,
    pub file: ModelFile,
    /// The weights' licence text, installed beside them.
    pub license_file: ModelFile,
    pub input: &'static str,
    /// The graph's input is `[1, 3, side, side]`, fixed in the file: the photo is scaled
    /// to fit it and padded with black on the right and at the bottom, as OpenCV's
    /// `FaceDetectorYN` pads.
    pub side: usize,
    /// The grids' strides, each with its outputs `cls_<s>`, `obj_<s>`, `bbox_<s>` and
    /// `kps_<s>`, one row per cell in row-major order.
    pub strides: [usize; 3],
    /// A face is kept when `sqrt(cls × obj)` reaches this.
    pub score_threshold: f32,
    /// A second pass fits the photo to this many pixels square in the input, for faces
    /// too large for the first: the detector finds faces of about 10 to 300 of its
    /// pixels (OpenCV Zoo's README), so a face filling the photo is found only smaller.
    pub close_up: usize,
    /// Of two boxes overlapping by more than this intersection over union, the lower
    /// scored goes.
    pub nms_iou: f32,
    /// At most this many faces per photo, the best scored.
    pub top_k: usize,
    /// Faces whose shorter side is smaller than this many pixels of the image analysed
    /// are dropped: too small to tell anyone by.
    pub min_face_px: f32,
    pub license: &'static str,
    pub attribution: &'static str,
}

/// The face embedder's contract: one graph from an aligned 112 × 112 RGB face to a
/// vector, compared by cosine similarity.
#[derive(Debug, Clone, Copy)]
pub struct EmbedderSpec {
    pub id: &'static str,
    pub file: ModelFile,
    /// The weights' licence text, installed beside them.
    pub license_file: ModelFile,
    pub input: &'static str,
    pub output: &'static str,
    /// The graph's input is `[1, 3, side, side]`, RGB, each value 0 to 255.
    pub side: usize,
    /// The vector's length.
    pub dims: usize,
    /// Where the five landmarks (the subject's right eye, left eye, nose tip, right and
    /// left mouth corners, so the first is on the image's left) go in the aligned face,
    /// in its pixels: ArcFace's template, which OpenCV's `FaceRecognizerSF` warps to.
    pub template: [[f32; 2]; 5],
    pub license: &'static str,
    pub attribution: &'static str,
}

/// How faces are grouped, per embedder: distances are cosine distances (1 − cosine
/// similarity) between unit vectors, 0 to 2. Tuned for [`FACES`]' embedder; another
/// embedder brings its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupingParams {
    /// Two unnamed faces at most this far apart are neighbours.
    pub link: f32,
    /// A face with at least this many neighbours (itself included) is a group's core:
    /// a group starts only where this many faces are close to each other.
    pub min_group: usize,
    /// Faces whose shorter side is smaller than this many pixels of the image analysed
    /// are kept and shown but neither grouped nor suggested: too small to recognise
    /// reliably.
    pub min_group_px: f32,
    /// A face is suggested for a person when its distance to them (the mean of its
    /// [`GroupingParams::votes`] nearest confirmed faces of theirs) is at most this.
    pub suggest: f32,
    /// How many of a person's confirmed faces must each be within
    /// [`GroupingParams::suggest`] of a face to suggest it (fewer when the person has
    /// fewer).
    pub votes: usize,
    /// The distance to the next nearest person must be greater by at least this.
    pub margin: f32,
}

/// The detector and the embedder RAWmakase runs together, with their pack's identity.
#[derive(Debug, Clone, Copy)]
pub struct FaceModels {
    /// The pack's folder name and the version of everything below and of this crate's
    /// pre/post-processing; stored with every face, so faces another pair or another
    /// version found are never mixed with these, and a change here rescans.
    pub id: &'static str,
    pub version: u32,
    pub detector: DetectorSpec,
    pub embedder: EmbedderSpec,
    pub grouping: GroupingParams,
}

impl FaceModels {
    /// What the catalog stores with each face and scan: the pair and its version.
    pub fn key(&self) -> String {
        format!("{}-v{}", self.id, self.version)
    }
}

/// YuNet (2023mar) and SFace (2021dec) from OpenCV Zoo: the pair digiKam runs. Both files are used as published, fetched from OpenCV's Hugging Face
/// repositories at pinned commits, else from OpenCV Zoo's GitHub repository at a pinned
/// commit, which holds the same bytes.
///
/// RAWmakase's mirror ([`pch/rawmakase-models`](https://huggingface.co/pch/rawmakase-models))
/// holds neither file yet. Once it does (under `yunet-2023mar/` and `sface-2021dec/`,
/// with the licences and a NOTICE as for the other models), each `url` becomes the
/// mirror's and OpenCV's Hugging Face URL its `fallback`.
pub const FACES: FaceModels = FaceModels {
    id: "yunet-2023mar-sface-2021dec",
    version: 1,
    detector: DetectorSpec {
        id: "yunet-2023mar",
        file: ModelFile {
            name: "face_detection_yunet_2023mar.onnx",
            size_bytes: 232_589,
            sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
            url: concat!(
                "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310",
                "/face_detection_yunet_2023mar.onnx"
            ),
            fallback: Some(concat!(
                "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models",
                "/face_detection_yunet/face_detection_yunet_2023mar.onnx"
            )),
        },
        license_file: ModelFile {
            name: "LICENSE-yunet",
            size_bytes: 1_085,
            sha256: "c83b8120c50ccbd4c4f96edf53141bdd566ebb8f8e9227e415326aa1b1aba958",
            url: concat!(
                "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310",
                "/LICENSE"
            ),
            fallback: Some(concat!(
                "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models",
                "/face_detection_yunet/LICENSE"
            )),
        },
        input: "input",
        side: 640,
        strides: [8, 16, 32],
        close_up: 320,
        score_threshold: 0.8,
        nms_iou: 0.3,
        top_k: 200,
        min_face_px: 25.0,
        license: "MIT (Copyright (c) 2020 Shiqi Yu), as OpenCV Zoo publishes the model. \
                  Trained on WIDER FACE, whose images are offered for non-commercial research.",
        attribution: "YuNet face detector (Wu, Peng and Yu, Machine Intelligence Research, \
                      2023), https://github.com/ShiqiYu/libfacedetection, from OpenCV Zoo \
                      (https://github.com/opencv/opencv_zoo), MIT.",
    },
    embedder: EmbedderSpec {
        id: "sface-2021dec",
        file: ModelFile {
            name: "face_recognition_sface_2021dec.onnx",
            size_bytes: 38_696_353,
            sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
            url: concat!(
                "https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524",
                "/face_recognition_sface_2021dec.onnx"
            ),
            fallback: Some(concat!(
                "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models",
                "/face_recognition_sface/face_recognition_sface_2021dec.onnx"
            )),
        },
        license_file: ModelFile {
            name: "LICENSE-sface",
            size_bytes: 11_358,
            sha256: "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
            url: concat!(
                "https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524",
                "/LICENSE"
            ),
            fallback: Some(concat!(
                "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models",
                "/face_recognition_sface/LICENSE"
            )),
        },
        input: "data",
        output: "fc1",
        side: 112,
        dims: 128,
        template: [
            [38.2946, 51.6963],
            [73.5318, 51.5014],
            [56.0252, 71.7366],
            [41.5493, 92.3655],
            [70.7299, 92.2041],
        ],
        license: "Apache-2.0, as OpenCV Zoo publishes the model. The SFace paper's models \
                  were trained on CASIA-WebFace, VGGFace2 and MS-Celeb-1M, research face \
                  datasets whose terms are non-commercial or which were withdrawn.",
        attribution: "SFace face recognition (Zhong et al., Sigmoid-Constrained Hypersphere \
                      Loss for Robust Face Recognition, IEEE TIP 2021), \
                      https://github.com/zhongyy/SFace, MobileFaceNet converted to ONNX by \
                      Chengrui Wang, from OpenCV Zoo (https://github.com/opencv/opencv_zoo), \
                      Apache-2.0.",
    },
    // SFace's own verification threshold is a cosine similarity of 0.363 (OpenCV
    // Zoo's `sface.py`): two faces at least that similar are likely one person. Linking
    // groups is stricter, as a chain of looser links joins strangers; to be tuned on
    // real libraries.
    grouping: GroupingParams {
        link: 0.5,
        min_group: 3,
        min_group_px: 64.0,
        suggest: 0.6,
        votes: 2,
        margin: 0.05,
    },
};

/// Every file the pack holds, in one folder: both models and their licences, so an
/// installed pack always carries them.
pub fn face_files() -> Vec<ModelFile> {
    vec![
        FACES.detector.file,
        FACES.detector.license_file,
        FACES.embedder.file,
        FACES.embedder.license_file,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZOO: &str =
        "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models";
    const YUNET_HF: &str = "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310";
    const SFACE_HF: &str = "https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524";

    #[test]
    fn the_models_are_pinned_with_their_licences() {
        let files = face_files();
        let names: Vec<&str> = files.iter().map(|f| f.name).collect();
        assert_eq!(
            names,
            [
                "face_detection_yunet_2023mar.onnx",
                "LICENSE-yunet",
                "face_recognition_sface_2021dec.onnx",
                "LICENSE-sface"
            ]
        );
        for file in &files {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(
                file.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            );
            let fallback = file.fallback.expect("a second source");
            assert!(file.url.starts_with(YUNET_HF) || file.url.starts_with(SFACE_HF));
            assert!(fallback.starts_with(ZOO), "{fallback}");
            for url in [file.url, fallback] {
                assert!(
                    url.starts_with("https://") && !url.contains("/main/"),
                    "{url}"
                );
            }
        }
        // The two commits and the zoo's are full hashes, so the bytes can't move.
        for pinned in [YUNET_HF, SFACE_HF, ZOO.trim_end_matches("/models")] {
            let commit = pinned.rsplit('/').next().unwrap();
            assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        // The pack shares no file name with the other models' folders.
        let denoise = rawmakase_inference::manifest::denoise_files();
        assert!(
            !files
                .iter()
                .any(|f| denoise.iter().any(|d| d.name == f.name))
        );
        assert_eq!(FACES.key(), "yunet-2023mar-sface-2021dec-v1");
    }
}
