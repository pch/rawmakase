//! Runs the real models. Ignored by default: set `RAWMAKASE_FACE_MODELS` to a folder
//! holding the pack's files (`manifest::face_files`) and `RAWMAKASE_ORT_LIB` to an ONNX
//! Runtime library. The tests with faces also need `RAWMAKASE_FACE_IMAGES`, paths of
//! JPEG or PNG photos with faces joined as `PATH` is: no photo of a person is committed.
//! `RAWMAKASE_FACE_PROVIDER=CoreML` runs them on CoreML, `RAWMAKASE_FACE_THREADS` sets
//! the CPU's threads.
use rawmakase_cancel::Cancel;
use rawmakase_faces::{
    CustomFile, CustomModels, FACES, Face, FaceFinder, RgbImage, embed::cosine_distance,
};
use rawmakase_inference::{LoadOptions, Provider};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn finder() -> FaceFinder {
    let dir = std::env::var("RAWMAKASE_FACE_MODELS").expect("RAWMAKASE_FACE_MODELS");
    let provider = match std::env::var("RAWMAKASE_FACE_PROVIDER").as_deref() {
        Ok("CoreML") => Provider::CoreML,
        _ => Provider::Cpu,
    };
    let threads = std::env::var("RAWMAKASE_FACE_THREADS")
        .ok()
        .and_then(|t| t.parse().ok());
    let options = LoadOptions {
        provider: Some(provider),
        threads,
        ..Default::default()
    };
    FaceFinder::load_with(&PathBuf::from(dir), &options).unwrap()
}

fn photos() -> Vec<(PathBuf, image::RgbImage)> {
    let paths = std::env::var_os("RAWMAKASE_FACE_IMAGES").expect("RAWMAKASE_FACE_IMAGES");
    std::env::split_paths(&paths)
        .map(|path| {
            let image = image::open(&path).unwrap().to_rgb8();
            (path, image)
        })
        .collect()
}

fn find(finder: &mut FaceFinder, image: &image::RgbImage) -> Vec<Face> {
    let stop = AtomicBool::new(false);
    let view = RgbImage::new(
        image.width() as usize,
        image.height() as usize,
        image.as_raw(),
    )
    .unwrap();
    finder.find(&view, Cancel::new(&stop)).unwrap()
}

/// A smooth gradient with a few discs: nothing a detector should take for a face.
fn no_faces() -> image::RgbImage {
    image::RgbImage::from_fn(900, 600, |x, y| {
        let disc = ((x as f32 - 300.0).powi(2) + (y as f32 - 300.0).powi(2)).sqrt() < 80.0;
        if disc {
            image::Rgb([200, 40, 40])
        } else {
            image::Rgb([(x / 4) as u8, (y / 3) as u8, 120])
        }
    })
}

#[test]
#[ignore = "needs the face models and an ONNX Runtime"]
fn a_photo_without_faces_has_none() {
    let mut finder = finder();
    assert!(find(&mut finder, &no_faces()).is_empty());
}

#[test]
#[ignore = "needs the face models, an ONNX Runtime and photos with faces"]
fn faces_are_found_and_the_same_face_mirrored_is_the_same_person() {
    let mut finder = finder();
    for (path, image) in photos() {
        let faces = find(&mut finder, &image);
        assert!(!faces.is_empty(), "no face in {}", path.display());
        for face in &faces {
            let length: f32 = face.embedding.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert_eq!(face.embedding.len(), FACES.embedder.dims);
            assert!((length - 1.0).abs() < 1e-4);
            assert!(face.bbox.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        // The same photo again gives the same faces, to the bit.
        assert_eq!(find(&mut finder, &image), faces);
        // Mirrored, each face is found where it went and is still that person: closer to
        // itself than SFace's own threshold for one person (a similarity of 0.363).
        let mirrored = image::imageops::flip_horizontal(&image);
        let flipped = find(&mut finder, &mirrored);
        let mut matched = 0;
        for face in faces
            .iter()
            .filter(|f| f.pixels >= FACES.grouping.min_group_px)
        {
            let centre = 1.0 - (face.bbox[0] + face.bbox[2] / 2.0);
            let Some(twin) = flipped.iter().find(|f| {
                (f.bbox[0] + f.bbox[2] / 2.0 - centre).abs() < face.bbox[2] / 4.0
                    && (f.bbox[1] - face.bbox[1]).abs() < face.bbox[3] / 4.0
            }) else {
                continue;
            };
            let distance = cosine_distance(&face.embedding, &twin.embedding);
            assert!(distance < 1.0 - 0.363, "{}: {distance}", path.display());
            matched += 1;
        }
        eprintln!(
            "{}: {} faces, {} matched mirrored",
            path.display(),
            faces.len(),
            matched
        );
        // Every pair's similarity, for a person to compare with what they know.
        for (i, a) in faces.iter().enumerate() {
            let row: Vec<String> = faces
                .iter()
                .map(|b| format!("{:.2}", 1.0 - cosine_distance(&a.embedding, &b.embedding)))
                .collect();
            eprintln!(
                "  face {i} at ({:.3}, {:.3}) {:.0} px, score {:.2}: {}",
                a.bbox[0],
                a.bbox[1],
                a.pixels,
                a.score,
                row.join(" ")
            );
        }
    }
}

/// How long a photo takes: detection, then each face's alignment and embedding. Run
/// with `--release --nocapture`.
#[test]
#[ignore = "needs the face models, an ONNX Runtime and photos; a measurement"]
fn time_per_photo() {
    let mut finder = finder();
    let stop = AtomicBool::new(false);
    for (path, image) in photos() {
        let view = RgbImage::new(
            image.width() as usize,
            image.height() as usize,
            image.as_raw(),
        )
        .unwrap();
        // Warm up: the first run of a session plans it.
        finder.find(&view, Cancel::new(&stop)).unwrap();
        let runs = 10;
        let (mut detect, mut embed, mut faces) = (0.0, 0.0, 0);
        for _ in 0..runs {
            let start = Instant::now();
            let found = finder.detect(&view, Cancel::new(&stop)).unwrap();
            let detected = Instant::now();
            for face in &found {
                finder.embed(&view, face, Cancel::new(&stop)).unwrap();
            }
            detect += (detected - start).as_secs_f64();
            embed += detected.elapsed().as_secs_f64();
            faces = found.len();
        }
        eprintln!(
            "{} ({}×{}, {} on {}): detection {:.1} ms, {} faces embedded in {:.1} ms ({:.1} ms each)",
            path.display(),
            image.width(),
            image.height(),
            FACES.key(),
            finder.provider().name(),
            detect * 1000.0 / runs as f64,
            faces,
            embed * 1000.0 / runs as f64,
            if faces > 0 {
                embed * 1000.0 / runs as f64 / faces as f64
            } else {
                0.0
            },
        );
    }
}

#[test]
#[ignore = "needs the face models, an ONNX Runtime and photos with faces"]
fn a_face_filling_the_photo_is_found() {
    let mut finder = finder();
    for (path, image) in photos() {
        let faces = find(&mut finder, &image);
        let Some(big) = faces.iter().max_by(|a, b| a.pixels.total_cmp(&b.pixels)) else {
            continue;
        };
        // The face with a fifth of its size around it, enlarged to 900 pixels.
        let (w, h) = (image.width() as f32, image.height() as f32);
        let [x, y, bw, bh] = big.bbox;
        let side = (bw * w).max(bh * h) * 1.05;
        let cx = (x + bw / 2.0) * w;
        let cy = (y + bh / 2.0) * h;
        let left = (cx - side / 2.0).clamp(0.0, w - side.min(w)) as u32;
        let top = (cy - side / 2.0).clamp(0.0, h - side.min(h)) as u32;
        let side = side.min(w).min(h) as u32;
        let crop = image::imageops::crop_imm(&image, left, top, side, side).to_image();
        let close = image::imageops::resize(&crop, 900, 900, image::imageops::FilterType::Triangle);
        let found = find(&mut finder, &close);
        eprintln!("{}: {} faces in the close-up", path.display(), found.len());
        assert!(
            found.iter().any(|f| f.bbox[2] > 0.5),
            "{}: no face filling the close-up",
            path.display()
        );
    }
}

/// The pack's files at the paths the user chose.
fn chosen(detector: &str, embedder: &str) -> CustomModels {
    let dir = PathBuf::from(std::env::var("RAWMAKASE_FACE_MODELS").expect("RAWMAKASE_FACE_MODELS"));
    CustomModels {
        detector: CustomFile::read(&dir.join(detector)).unwrap(),
        embedder: CustomFile::read(&dir.join(embedder)).unwrap(),
    }
}

#[test]
#[ignore = "needs the face models, an ONNX Runtime and photos with faces"]
fn model_files_of_the_contract_chosen_by_hand_find_what_the_pack_finds() {
    let models = chosen(FACES.detector.file.name, FACES.embedder.file.name);
    let mut custom = FaceFinder::load_files(&models, &LoadOptions::default()).unwrap();
    let mut pack = finder();
    for (path, image) in photos() {
        let (a, b) = (find(&mut pack, &image), find(&mut custom, &image));
        assert!(!a.is_empty(), "{}", path.display());
        assert_eq!(a, b, "{}", path.display());
    }
    assert_ne!(models.key(), FACES.key());
}

#[test]
#[ignore = "needs the face models and an ONNX Runtime"]
fn model_files_that_break_the_contract_are_refused() {
    let refused =
        |models: &CustomModels| match FaceFinder::load_files(models, &LoadOptions::default()) {
            Ok(_) => panic!("loaded"),
            Err(e) => e.to_string(),
        };
    // Each in the other's place: neither input is the other's shape.
    let swapped = chosen(FACES.embedder.file.name, FACES.detector.file.name);
    let why = refused(&swapped);
    assert!(why.contains("detector's input"), "{why}");
    // The detector twice: the embedder has twelve outputs, not one.
    let twice = chosen(FACES.detector.file.name, FACES.detector.file.name);
    let why = refused(&twice);
    assert!(why.contains("embedder"), "{why}");
}

#[test]
fn model_files_changed_since_they_were_chosen_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (detector, embedder) = (dir.path().join("d.onnx"), dir.path().join("e.onnx"));
    std::fs::write(&detector, b"one").unwrap();
    std::fs::write(&embedder, b"two").unwrap();
    let models = CustomModels {
        detector: CustomFile::read(&detector).unwrap(),
        embedder: CustomFile::read(&embedder).unwrap(),
    };
    std::fs::write(&embedder, b"three").unwrap();
    let why = match FaceFinder::load_files(&models, &LoadOptions::default()) {
        Ok(_) => panic!("loaded"),
        Err(e) => e.to_string(),
    };
    assert!(why.contains("changed since it was chosen"), "{why}");
    std::fs::remove_file(&detector).unwrap();
    let why = match FaceFinder::load_files(&models, &LoadOptions::default()) {
        Ok(_) => panic!("loaded"),
        Err(e) => e.to_string(),
    };
    assert!(why.contains("cannot read"), "{why}");
}
