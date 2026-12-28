//! `rawmakase thumbnail`, as a freedesktop thumbnailer runs it
//! (`rawmakase thumbnail --size %s %i %o`): upright, sized, a PNG when asked
//! for one, an existing output replaced, and the imported lens profiles left
//! unread.
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// An 800×400 JPEG whose EXIF says Orientation 6 (turned a quarter
/// clockwise), red on its left half and blue on its right.
fn turned_jpeg(path: &Path) {
    use image::ImageEncoder;
    let image = image::RgbImage::from_fn(800, 400, |x, _| {
        if x < 400 {
            image::Rgb([220, 0, 0])
        } else {
            image::Rgb([0, 0, 220])
        }
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .write_image(&image, 800, 400, image::ExtendedColorType::Rgb8)
        .unwrap();
    // Big-endian TIFF: one IFD entry, Orientation (0x0112), SHORT, 1, 6.
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
    let mut app1 = vec![0xff, 0xe1];
    app1.extend(((exif.len() + 2) as u16).to_be_bytes());
    app1.extend(exif);
    jpeg.splice(2..2, app1);
    std::fs::write(path, jpeg).unwrap();
}

/// `rawmakase` run with `args` and its data folder in `home`, stopped if it
/// hasn't finished in 30 seconds.
fn rawmakase(home: &Path, args: &[&std::ffi::OsStr]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rawmakase"))
        .args(args)
        .env("RAWMAKASE_DATA_DIR", home.join("data"))
        .env("HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_CACHE_HOME", home)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            panic!("rawmakase {args:?} still running after 30 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn writes_an_upright_png_of_the_size_asked_for() {
    let home = tempfile::tempdir().unwrap();
    let input = home.path().join("turned.jpg");
    turned_jpeg(&input);
    // The thumbnailer's output is a temporary name ending in .png; one left
    // there by an earlier run is replaced.
    let output = home.path().join("thumbnail.png");
    std::fs::write(&output, b"an older thumbnail").unwrap();
    let run = rawmakase(
        home.path(),
        &[
            "thumbnail".as_ref(),
            "--size".as_ref(),
            "256".as_ref(),
            input.as_ref(),
            output.as_ref(),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let bytes = std::fs::read(&output).unwrap();
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::Png
    );
    let image = image::load_from_memory(&bytes).unwrap().into_rgb8();
    // Upright: 400 wide by 800 tall, shrunk to 256 on its long side, the
    // left half's red now on top.
    assert_eq!(image.dimensions(), (128, 256));
    assert!(
        image.get_pixel(64, 32)[0] > 150,
        "{:?}",
        image.get_pixel(64, 32)
    );
    assert!(
        image.get_pixel(64, 224)[2] > 150,
        "{:?}",
        image.get_pixel(64, 224)
    );
}

#[test]
fn a_file_without_a_thumbnail_fails_and_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let input = home.path().join("broken.ARW");
    std::fs::write(&input, b"not a photo at all, only some text").unwrap();
    let output = home.path().join("thumbnail.png");
    let run = rawmakase(
        home.path(),
        &[
            "thumbnail".as_ref(),
            "--size".as_ref(),
            "256".as_ref(),
            input.as_ref(),
            output.as_ref(),
        ],
    );
    assert!(!run.status.success());
    assert!(!String::from_utf8_lossy(&run.stderr).is_empty());
    assert!(!output.exists());
}

/// A lens profile that can't be read without hanging (a FIFO no one writes
/// to) is never opened: with 3,024 Adobe profiles imported, reading them took
/// 1.9 s of each thumbnail's 1.9 s, as the command opened the RAW for
/// developing. The RAW (a chart with no preview, which fails) is the case
/// that waited on the profile before; the JPEG is the usual case working with
/// the profile there.
#[cfg(unix)]
#[test]
fn reads_no_lens_profiles() {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("data/lens-profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    let fifo = profiles.join("Hangs.lcp");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let input = home.path().join("turned.jpg");
    turned_jpeg(&input);
    let output = home.path().join("thumbnail.png");
    let run = rawmakase(
        home.path(),
        &[
            "thumbnail".as_ref(),
            "--size".as_ref(),
            "128".as_ref(),
            input.as_ref(),
            output.as_ref(),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(output.exists());
    // A RAW, which this chart is, though it holds no preview: it says so
    // rather than waiting on the profile.
    let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/charts/synthetic-d65.dng");
    let output = home.path().join("chart.png");
    let run = rawmakase(
        home.path(),
        &["thumbnail".as_ref(), chart.as_ref(), output.as_ref()],
    );
    assert!(!run.status.success());
    assert!(!output.exists());
}
