//! Read-only release benchmark of the thumbnails the Library (640 pixels) and
//! Import Photos (240) make: `rawmakase thumbnail --size EDGE`, encoded as a
//! fast PNG into the temporary folder, timed on each file given, after one
//! untimed run. `synth` writes a synthetic photo (gradients, edges and grain)
//! as a PPM, to encode as a JPEG (`cjpeg`) or HEIC (`sips`) to time.
//!
//! ```sh
//! cargo run --release --example thumbnail_benchmark -- synth OUT.ppm WIDTH HEIGHT
//! cargo run --release --example thumbnail_benchmark -- time EDGE RUNS FILE...
//! ```
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("synth") => synth(&args[1], args[2].parse()?, args[3].parse()?),
        Some("time") => {
            let edge: u32 = args[1].parse()?;
            let runs: usize = args[2].parse()?;
            let out = std::env::temp_dir().join("rawmakase-thumbnail-benchmark.png");
            for file in &args[3..] {
                let path = std::path::Path::new(file);
                rawmakase::thumbnail::command(path, &out, Some(edge))?;
                let mut times: Vec<f64> = (0..runs)
                    .map(|_| {
                        let start = Instant::now();
                        rawmakase::thumbnail::command(path, &out, Some(edge)).unwrap();
                        start.elapsed().as_secs_f64() * 1000.
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                let size = image::image_dimensions(&out)?;
                println!(
                    "{file}: median {:.1} ms (min {:.1}) -> {}x{}",
                    times[runs / 2],
                    times[0],
                    size.0,
                    size.1
                );
            }
            Ok(())
        }
        _ => anyhow::bail!("synth OUT.ppm WIDTH HEIGHT | time EDGE RUNS FILE..."),
    }
}

/// A photo-like picture: smooth gradients, hard edges and fine grain, so the
/// JPEG and HEVC coders see detail at every frequency.
fn synth(out: &str, width: u32, height: u32) -> anyhow::Result<()> {
    let mut seed = 0x9e37_79b9_u32;
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let grain = (seed % 25) as f32 - 12.;
        let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
        let rings = ((u * 40.).sin() * (v * 31.).cos() * 60.) + ((u * v * 900.).sin() * 25.);
        let block = if ((x / 97) + (y / 61)) % 5 == 0 {
            70.
        } else {
            0.
        };
        let r = 40. + 160. * u + rings + block + grain;
        let g = 60. + 120. * v - rings * 0.5 + grain;
        let b = 200. - 150. * u * v + block * 0.6 + grain;
        image::Rgb([r, g, b].map(|c| c.clamp(0., 255.) as u8))
    });
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    ppm.extend_from_slice(image.as_raw());
    std::fs::write(out, ppm)?;
    Ok(())
}
